use super::pieces::{repeat_tip, Drawer, Want};
use super::App;

pub(super) enum Control {
    Like,
    Shuffle,
    Repeat,
    Queue,
}

impl App {
    /// Returns what to tell about it. Showing that is up to the caller.
    pub(super) fn control(&mut self, control: Control) -> Option<String> {
        let message = match control {
            Control::Like => match self.current.as_ref().map(|track| track.id).filter(|_| self.user.is_some()) {
                None => "Nothing is playing",
                Some(id) => {
                    let liked = !self.liked_ids.contains(&id);
                    self.set_liked(id, liked);
                    if liked { "Added to your liked songs" } else { "Removed from your liked songs" }
                }
            },
            Control::Shuffle => {
                // In a jam the room answers later, so `shuffle_on` would still tell the old state.
                let on = !self.shuffle_on();
                self.toggle_shuffle();
                if on { "Shuffle on" } else { "Shuffle off" }
            }
            Control::Repeat => {
                let mode = self.next_repeat_mode();
                self.set_repeat(mode);
                repeat_tip(mode)
            }
            Control::Queue => {
                match self.drawer.take() {
                    Some(Drawer::Queue) => {}
                    None => self.carry_out(Want::Queue),
                    // The queue can be open beneath another drawer, where it was not seen.
                    Some(_) => {
                        self.jam_tab = false;
                        if !self.queue_is_open() {
                            self.carry_out(Want::Queue);
                        }
                    }
                }
                return None;
            }
        };
        Some(message.to_owned())
    }

    /// For the command line and the tray. The window may be out of sight, so the desktop is told as well.
    pub(super) fn control_from_outside(&mut self, control: Control) {
        let is_like = matches!(control, Control::Like);
        let Some(message) = self.control(control) else { return };
        let song = self.current.as_ref().filter(|_| is_like && self.user.is_some());
        let about = song.map_or_default(|track| format!("{} – {}", track.title, track.artist_name()));
        #[cfg(test)]
        self.notified.push((message.clone(), about));
        #[cfg(not(test))]
        super::notify(&message, &about, Some("oxytide-control"));
        self.toast(message);
    }

    /// In percent: "40" sets it, "+5" and "-5" change it.
    pub(super) fn volume_command(&mut self, value: &str) {
        let Ok(percent) = value.parse::<i32>() else {
            log::warn!("not a volume: {value:?}");
            return;
        };
        let from = if value.starts_with(['+', '-']) { self.cfg.volume } else { 0.0 };
        self.set_volume(from + percent as f32 / 100.0);
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{pos2, vec2, Event, Key, Modifiers, MouseWheelUnit, PointerButton};

    use super::Control;
    use crate::app::test_app::{song, TestApp};
    use crate::app::{Dialog, Loc, SettingsTab, View};
    use crate::config::RepeatMode;
    use crate::net::{Cmd, Ev};
    use crate::system::SysEvent;
    use crate::ui::icons;

    const CTRL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };

    fn app() -> TestApp {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.frame(vec![]);
        test
    }

    fn event(key: Key, modifiers: Modifiers, pressed: bool) -> Event {
        Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
    }

    /// Presses and lets go.
    fn tap(test: &mut TestApp, key: Key, modifiers: Modifiers) {
        test.modifiers = modifiers;
        test.frame(vec![event(key, modifiers, true), event(key, modifiers, false)]);
        test.modifiers = Modifiers::NONE;
        test.frame(vec![]);
    }

    /// Long enough for the keyboard to repeat the key.
    fn hold(test: &mut TestApp, key: Key, modifiers: Modifiers) {
        test.modifiers = modifiers;
        for _ in 0..3 {
            test.frame(vec![event(key, modifiers, true)]);
        }
        test.modifiers = Modifiers::NONE;
        test.frame(vec![event(key, modifiers, false)]);
    }

    fn said(test: &TestApp) -> Option<&str> {
        test.app.toast.as_ref().map(|(text, _)| text.as_str())
    }

    fn likes_sent(test: &mut TestApp) -> Vec<(u64, bool)> {
        std::iter::from_fn(|| test.commands.try_recv().ok())
            .filter_map(|cmd| match cmd {
                Cmd::SetLiked { track_id, liked } => Some((track_id, liked)),
                _ => None,
            })
            .collect()
    }

    /// What the letters would change.
    fn state(test: &TestApp) -> (usize, bool, RepeatMode, bool) {
        let shows_queue = test.app.queue_open || test.app.drawer.is_some();
        (test.app.liked_ids.len(), test.app.cfg.shuffle, test.app.cfg.repeat, shows_queue)
    }

    const UNTOUCHED: (usize, bool, RepeatMode, bool) = (0, false, RepeatMode::Off, false);

    #[test]
    fn l_likes_the_song_that_plays_and_takes_it_back() {
        let mut test = app();
        tap(&mut test, Key::L, Modifiers::NONE);
        assert!(test.app.liked_ids.contains(&2));
        assert_eq!((likes_sent(&mut test), said(&test)), (vec![(2, true)], Some("Added to your liked songs")));
        tap(&mut test, Key::L, Modifiers::NONE);
        assert!(!test.app.liked_ids.contains(&2));
        assert_eq!((likes_sent(&mut test), said(&test)), (vec![(2, false)], Some("Removed from your liked songs")));
    }

    #[test]
    fn s_and_r_change_shuffle_and_repeat() {
        let mut test = app();
        for (on, message) in [(true, "Shuffle on"), (false, "Shuffle off")] {
            tap(&mut test, Key::S, Modifiers::NONE);
            assert_eq!((test.app.cfg.shuffle, said(&test)), (on, Some(message)));
        }
        for (mode, message) in [(RepeatMode::All, "Repeat: all"), (RepeatMode::One, "Repeat: this track"), (RepeatMode::Off, "Repeat: off")] {
            tap(&mut test, Key::R, Modifiers::NONE);
            assert_eq!((test.app.cfg.repeat, said(&test)), (mode, Some(message)));
        }
    }

    /// The room answers later, so the message cannot read it.
    #[test]
    fn in_a_jam_the_message_tells_what_was_asked_for() {
        let mut test = app();
        test.app.join_silent_jam();
        for (key, message) in [(Key::S, "Shuffle on"), (Key::R, "Repeat: all")] {
            tap(&mut test, key, Modifiers::NONE);
            assert_eq!(said(&test), Some(message));
        }
        assert_eq!((test.app.cfg.shuffle, test.app.cfg.repeat), (false, RepeatMode::Off), "they are the room's");
    }

    #[test]
    fn a_key_held_down_counts_once() {
        let mut test = app();
        for key in [Key::L, Key::S, Key::R, Key::Q] {
            hold(&mut test, key, Modifiers::NONE);
        }
        assert_eq!(state(&test), (1, true, RepeatMode::All, true));
        assert_eq!(likes_sent(&mut test), [(2, true)]);

        hold(&mut test, Key::Questionmark, Modifiers::SHIFT);
        assert!(test.app.settings_open && test.app.settings_tab == SettingsTab::Shortcuts);
        assert_eq!(state(&test), (1, true, RepeatMode::All, true));
    }

    #[test]
    fn letters_with_ctrl_alt_or_command_do_nothing() {
        let mac = Modifiers { mac_cmd: true, command: true, ..Modifiers::NONE };
        let ctrl_alt = Modifiers { alt: true, ..CTRL };
        for modifiers in [CTRL, Modifiers::ALT, Modifiers::COMMAND, mac, ctrl_alt] {
            let mut test = app();
            for key in [Key::L, Key::S, Key::R, Key::Q] {
                tap(&mut test, key, modifiers);
            }
            assert_eq!((state(&test), said(&test)), (UNTOUCHED, None), "{modifiers:?}");
        }
    }

    #[test]
    fn letters_are_for_the_field_while_typing() {
        type Field = (&'static str, fn(&mut TestApp), fn(&TestApp) -> String);
        let fields: [Field; 3] = [
            ("the search", |test| tap(test, Key::F, CTRL), |test| test.app.search_query.clone()),
            (
                "the name of a playlist",
                |test| test.app.dialog = Some(Dialog::Create { text: String::new() }),
                |test| match &test.app.dialog {
                    Some(Dialog::Create { text }) => text.clone(),
                    _ => panic!("the dialog is gone"),
                },
            ),
            (
                "the filter of a list",
                |test| {
                    test.open_songs(4);
                    test.frame(vec![]);
                    let field = test.frame(vec![]).containing("Filter songs")[0].center();
                    test.click(field);
                },
                |test| test.app.list_filter.clone(),
            ),
        ];
        for (name, enter, typed) in fields {
            let mut test = app();
            enter(&mut test);
            for _ in 0..3 {
                test.frame(vec![]);
            }
            for (key, letter) in [(Key::L, "l"), (Key::S, "s"), (Key::R, "r"), (Key::Q, "q")] {
                test.frame(vec![event(key, Modifiers::NONE, true), Event::Text(letter.into()), event(key, Modifiers::NONE, false)]);
            }
            assert_eq!(typed(&test), "lsrq", "{name}");
            assert_eq!(state(&test), UNTOUCHED, "{name}");
        }
    }

    #[test]
    fn the_keys_rest_under_dialogs_settings_and_in_winamp() {
        type Cover = (&'static str, fn(&mut TestApp));
        let covers: [Cover; 3] = [
            ("a dialog", |test| test.app.dialog = Some(Dialog::Delete { uuid: "Evening".into(), title: "Evening".into() })),
            ("the settings", |test| test.app.settings_open = true),
            ("signed out", |test| test.app.user = None),
        ];
        for (name, cover) in covers {
            let mut test = app();
            cover(&mut test);
            test.frame(vec![]);
            for key in [Key::L, Key::S, Key::R, Key::Q] {
                tap(&mut test, key, Modifiers::NONE);
            }
            tap(&mut test, Key::Questionmark, Modifiers::SHIFT);
            assert_eq!(state(&test), UNTOUCHED, "{name}");
            assert!(test.app.settings_tab != SettingsTab::Shortcuts, "{name}");
        }

        let mut test = app();
        let ctx = test.ctx.clone();
        test.app.enter_winamp(&ctx);
        test.frame(vec![]);
        tap(&mut test, Key::S, Modifiers::NONE);
        tap(&mut test, Key::R, Modifiers::NONE);
        assert_eq!((state(&test), said(&test)), ((0, true, RepeatMode::All, false), None), "Winamp's S and R");
        tap(&mut test, Key::L, Modifiers::NONE);
        assert!(test.app.liked_ids.is_empty() && test.app.winamp.is_none(), "Winamp's L goes back to Oxytide's look");
    }

    #[test]
    fn without_a_song_or_signed_out_a_like_says_that_nothing_is_playing() {
        let without: [fn(&mut TestApp); 2] = [|test| test.app.current = None, |test| test.app.user = None];
        for leave_out in without {
            let mut test = app();
            leave_out(&mut test);
            assert_eq!(test.app.control(Control::Like).as_deref(), Some("Nothing is playing"));
            assert_eq!((test.app.liked_ids.len(), likes_sent(&mut test)), (0, vec![]));
        }
    }

    #[test]
    fn without_a_song_l_changes_nothing() {
        let mut test = app();
        test.app.current = None;
        test.frame(vec![]);
        tap(&mut test, Key::L, Modifiers::NONE);
        assert_eq!((test.app.liked_ids.len(), likes_sent(&mut test), said(&test)), (0, vec![], None));
    }

    /// Whether it is the search, the open list and how far back and forward one can go.
    fn place(test: &TestApp) -> (bool, Option<String>, usize, usize) {
        let list = test.app.open_playlist.as_ref().map(|open| open.uuid.clone());
        (test.app.view == View::Search, list, test.app.history.len(), test.app.forward_history.len())
    }

    /// On a playlist, with two places to go back to.
    fn on_a_playlist() -> TestApp {
        let mut test = app();
        test.open_songs(4);
        test.app.history = vec![Loc::Home, Loc::Search];
        test.frame(vec![]);
        test
    }

    #[test]
    fn alt_and_an_arrow_go_back_and_forward_and_do_not_seek() {
        let mut test = on_a_playlist();
        let mut with_mouse = on_a_playlist();
        for (key, button) in [(Key::ArrowLeft, PointerButton::Extra1), (Key::ArrowRight, PointerButton::Extra2)] {
            tap(&mut test, key, Modifiers::ALT);
            with_mouse.press(pos2(700.0, 500.0), button);
            assert_eq!(place(&test), place(&with_mouse), "{key:?}");
        }
        assert!(test.app.view == View::Playlists);
        hold(&mut test, Key::ArrowLeft, Modifiers::ALT);
        assert!(test.app.view == View::Search && test.app.history.len() == 1, "held down, it goes back once");
        assert_eq!(test.app.position, 100.0);

        test.app.settings_open = true;
        tap(&mut test, Key::ArrowLeft, Modifiers::ALT);
        assert_eq!((test.app.history.len(), test.app.position), (1, 100.0), "in the settings");
    }

    #[test]
    fn with_alt_the_arrows_do_nothing_else() {
        let alt_shift = Modifiers { shift: true, ..Modifiers::ALT };
        let mut test = on_a_playlist();
        test.app.forward_history = vec![Loc::Home];
        test.app.cfg.volume = 0.5;
        let now = |test: &TestApp| (place(test), test.app.queue_index, test.app.position, test.app.cfg.volume);
        let before = now(&test);
        let arrows = [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown];
        let with_more = [alt_shift, Modifiers { alt: true, ..CTRL }].into_iter().flat_map(|modifiers| arrows.map(|key| (key, modifiers)));
        for (key, modifiers) in with_more.chain([(Key::ArrowUp, Modifiers::ALT), (Key::ArrowDown, Modifiers::ALT)]) {
            tap(&mut test, key, modifiers);
            assert_eq!(now(&test), before, "{key:?}, {modifiers:?}");
        }
    }

    #[test]
    fn ctrl_and_an_arrow_still_change_the_song() {
        let mut test = app();
        tap(&mut test, Key::ArrowRight, CTRL);
        assert_eq!(test.app.queue_index, 2);
        tap(&mut test, Key::ArrowLeft, CTRL);
        assert_eq!(test.app.queue_index, 1);
    }

    #[test]
    fn a_question_mark_opens_the_shortcuts() {
        for modifiers in [Modifiers::NONE, Modifiers::SHIFT] {
            let mut test = app();
            test.modifiers = modifiers;
            test.frame(vec![event(Key::Questionmark, modifiers, true), Event::Text("?".into()), event(Key::Questionmark, modifiers, false)]);
            test.frame(vec![]);
            assert!(test.app.settings_open && test.app.settings_tab == SettingsTab::Shortcuts, "{modifiers:?}");

            let mut test = app();
            test.modifiers = modifiers;
            test.frame(vec![event(Key::Slash, modifiers, true), Event::Text("/".into()), event(Key::Slash, modifiers, false)]);
            test.modifiers = Modifiers::NONE;
            for _ in 0..3 {
                test.frame(vec![]);
            }
            test.frame(vec![Event::Text("x".into())]);
            assert_eq!((test.app.search_query.as_str(), test.app.settings_open), ("x", false), "{modifiers:?}");
        }
    }

    /// With Shift let go first, the key comes up as "/", and egui still takes "?" for held.
    #[test]
    fn a_question_mark_works_again_after_shift_was_let_go_first() {
        let mut test = app();
        for attempt in 1..=2 {
            test.modifiers = Modifiers::SHIFT;
            test.frame(vec![event(Key::Questionmark, Modifiers::SHIFT, true)]);
            test.modifiers = Modifiers::NONE;
            test.frame(vec![event(Key::Slash, Modifiers::NONE, false)]);
            assert!(test.app.settings_open && test.app.settings_tab == SettingsTab::Shortcuts, "attempt {attempt}");
            (test.app.settings_open, test.app.settings_tab) = (false, SettingsTab::Playback);
            test.frame(vec![]);
        }
    }

    fn notified(test: &mut TestApp) -> Vec<(String, String)> {
        std::mem::take(&mut test.app.notified)
    }

    fn pair(title: &str, body: &str) -> (String, String) {
        (title.to_owned(), body.to_owned())
    }

    #[test]
    fn commands_like_shuffle_and_repeat_show_it_and_notify() {
        let mut test = app();
        let steps = [
            ("like", "Added to your liked songs", "Song 2 – Artist 2"),
            ("like", "Removed from your liked songs", "Song 2 – Artist 2"),
            ("shuffle", "Shuffle on", ""),
            ("shuffle", "Shuffle off", ""),
            ("repeat", "Repeat: all", ""),
            ("repeat", "Repeat: this track", ""),
            ("repeat", "Repeat: off", ""),
        ];
        for (command, message, body) in steps {
            test.app.ipc_message(command);
            assert_eq!((notified(&mut test), said(&test)), (vec![pair(message, body)], Some(message)), "{command}");
        }
        assert_eq!(likes_sent(&mut test), [(2, true), (2, false)]);
        assert_eq!((test.app.cfg.shuffle, test.app.cfg.repeat), (false, RepeatMode::Off));
    }

    #[test]
    fn a_like_from_outside_without_a_song_notifies_that_nothing_is_playing() {
        let without: [fn(&mut TestApp); 2] = [|test| test.app.current = None, |test| test.app.user = None];
        for leave_out in without {
            let mut test = app();
            leave_out(&mut test);
            test.app.ipc_message("like");
            assert_eq!(said(&test), Some("Nothing is playing"));
            assert_eq!(notified(&mut test), [pair("Nothing is playing", "")]);
            assert_eq!((test.app.liked_ids.len(), likes_sent(&mut test)), (0, vec![]));
        }
    }

    #[test]
    fn commands_change_the_volume_without_a_word() {
        let mut test = app();
        test.app.cfg.volume = 0.8;
        let steps = [("mute", 0), ("mute", 80), ("volume 40", 40), ("volume +5", 45), ("volume -5", 40), ("volume 999", 100), ("volume +5", 100), ("volume -999", 0), ("volume -5", 0), ("volume +5", 5), ("volume 0", 0), ("volume 100", 100)];
        for (command, percent) in steps {
            test.app.ipc_message(command);
            assert_eq!((test.app.cfg.volume * 100.0).round() as i32, percent, "{command}");
        }
        for command in ["volume abc", "volume ", "volume 5.5", "volume +"] {
            test.app.ipc_message(command);
            assert_eq!(test.app.cfg.volume, 1.0, "{command}");
        }
        assert_eq!((notified(&mut test), said(&test)), (vec![], None));
    }

    /// Paused in the tray, the next frame can be two seconds away.
    #[test]
    fn a_command_is_told_to_the_desktop_at_once() {
        let mut test = app();
        let (sender, receiver) = std::sync::mpsc::channel();
        test.app.link_rx = receiver;
        for command in ["volume 40", "shuffle"] {
            sender.send(command.to_owned()).unwrap();
        }
        test.frame(vec![]);
        let told = test.app.system.controls().unwrap();
        assert_eq!((told.volume, told.shuffle), (0.4, true));
    }

    #[test]
    fn the_like_of_the_tray_menu_does_what_the_command_does() {
        let mut test = app();
        test.app.system.ask(SysEvent::Like);
        test.frame(vec![]);
        assert_eq!(likes_sent(&mut test), [(2, true)]);
        assert_eq!(notified(&mut test), [pair("Added to your liked songs", "Song 2 – Artist 2")]);
        assert_eq!(said(&test), Some("Added to your liked songs"));
    }

    #[test]
    fn the_tray_knows_whether_the_song_is_liked() {
        let mut test = app();
        let steps: [fn(&mut TestApp); 4] = [
            |test| test.app.set_liked(2, true),
            |test| test.app.user = None,
            |test| test.app.user = Some(crate::app::User { name: "Alex".into(), country: "US".into() }),
            |test| test.app.current = None,
        ];
        for step in steps {
            step(&mut test);
            test.frame(vec![]);
        }
        assert_eq!(test.app.system.likes, [Some(false), Some(true), None, Some(true), None]);
    }

    #[test]
    fn the_api_tells_which_songs_are_liked() {
        let mut test = app();
        let liked = |test: &TestApp| {
            let songs = test.app.overlay_song().unwrap();
            (songs.now.liked, songs.next.map(|next| next.liked))
        };
        assert_eq!(liked(&test), (false, Some(false)));
        test.app.set_liked(2, true);
        assert_eq!(liked(&test), (true, Some(false)), "a heart changed by hand");
        let list = Ev::PlaylistTracks { uuid: "liked".into(), tracks: vec![song(3)], stamp: None, whole: true, missing: Vec::new(), asked: u64::MAX };
        test.events.send(list).unwrap();
        test.frame(vec![]);
        assert_eq!(liked(&test), (false, Some(true)), "the list from TIDAL");
    }

    #[test]
    fn the_shortcuts_page_lists_the_keys() {
        let mut test = app();
        (test.app.settings_open, test.app.settings_tab) = (true, SettingsTab::Shortcuts);
        test.frame(vec![Event::PointerMoved(pos2(900.0, 450.0))]);
        let down = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -40.0), modifiers: Modifiers::NONE };
        let (left, right) = (icons::ARROW_LEFT, icons::ARROW_RIGHT);
        let rows: [(&str, &[(&str, usize)]); 6] = [
            ("Like the current song, or take the like back", &[("L", 1)]),
            ("Shuffle on / off", &[("S", 1)]),
            ("Repeat: off, all, this track", &[("R", 1)]),
            ("Open or close the queue", &[("Q", 1)]),
            ("Back / forward", &[("Alt", 2), (left, 1), (right, 1), ("+", 2), ("or", 1)]),
            ("Show this list", &[("?", 1)]),
        ];
        for (what, keys) in rows {
            // The page scrolls, and the rows are in the order in which they are asked for.
            let (drawn, label) = std::iter::from_fn(|| {
                let drawn = test.frame(vec![]);
                test.frame(vec![down.clone()]);
                Some(drawn)
            })
            .take(40)
            .find_map(|drawn| drawn.texts(what).first().copied().map(|label| (drawn, label)))
            .unwrap_or_else(|| panic!("there is no \"{what}\""));
            for &(key, count) in keys {
                let found = drawn.texts(key).into_iter().filter(|text| (text.center().y - label.center().y).abs() < 10.0 && text.left() > label.right());
                assert_eq!(found.count(), count, "{what}: {key}");
            }
        }
    }
}
