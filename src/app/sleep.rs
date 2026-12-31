//! The sleep timer: the music fades out after a while, or stops with the song that plays.

use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Rect};

use super::elsewhere::Pause;
use super::pieces::menu_scroll;
use super::{menu_item, App};
use crate::audio::AudioCmd;
use crate::theme::look;
use crate::ui::{self, icons};

const FADE: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Sleep {
    At(Instant),
    /// The one that plays then.
    AfterSong,
}

impl Sleep {
    fn label(this: Option<Self>, now: Instant) -> String {
        match this {
            None => "Sleep timer".into(),
            Some(Self::At(at)) => format!("Sleep timer · {} min", minutes_until(at, now)),
            Some(Self::AfterSong) => "Sleep timer · end of the song".into(),
        }
    }
}

/// The menu of the settings button.
pub(super) const MENU: &str = "profile_menu";
const LIST: &str = "sleep_timer";
const LIST_WIDTH: f32 = 170.0;

/// The width that the menu of the settings button needs for its entry, with the arrow at its end.
pub(super) fn entry_width(ui: &egui::Ui, label: &str) -> f32 {
    let text = ui.painter().layout_no_wrap(label.into(), egui::FontId::proportional(14.5), Color32::PLACEHOLDER);
    42.0 + text.size().x + 32.0
}

fn minutes_until(at: Instant, now: Instant) -> u64 {
    (at.saturating_duration_since(now).as_secs_f64() / 60.0).ceil().max(1.0) as u64
}

impl App {
    pub(super) fn set_sleep(&mut self, sleep: Option<Sleep>) {
        if self.in_jam() {
            return;
        }
        self.wakes();
        self.sleep = sleep;
        match sleep {
            Some(Sleep::At(at)) => self.toast(format!("The music stops in {} minutes", minutes_until(at, Instant::now()))),
            Some(Sleep::AfterSong) => self.toast("The music stops after this song".into()),
            None => {}
        }
    }

    pub(super) fn look_at_sleep(&mut self, now: Instant) {
        if self.fades_to_sleep || !matches!(self.sleep, Some(Sleep::At(at)) if at <= now) {
            return;
        }
        if !self.playing || self.finished {
            self.sleep = None;
            return;
        }
        self.fades_to_sleep = true;
        if self.loading.is_some() {
            // it may be loaded again after a break: Play goes on with the same listen
            let interrupted = self.interrupted;
            self.waits_at(self.position);
            self.interrupted = interrupted;
        } else {
            self.audio.send(AudioCmd::FadeOut(FADE));
        }
    }

    /// Something was done to the music: it is as loud as before, and the timer is over with its fade.
    pub(super) fn wakes(&mut self) {
        if self.ends_sleep() {
            self.audio.send(AudioCmd::EndFade);
        }
    }

    /// The fade is over, and the timer with it. The answer is whether there was one.
    pub(super) fn ends_sleep(&mut self) -> bool {
        let fades = std::mem::take(&mut self.fades_to_sleep);
        if fades {
            self.sleep = None;
        }
        fades
    }

    /// The song has ended or is given up. If the timer was for it, what follows waits.
    pub(super) fn song_is_over(&mut self) {
        self.fades_to_sleep |= self.sleep == Some(Sleep::AfterSong);
    }

    /// Whether a song that comes up by itself waits for Play.
    pub(super) fn holds_next(&self) -> bool {
        self.fades_to_sleep || self.pause == Some(Pause::Holds)
    }

    /// The song of the queue is put in where it was to begin, and waits for Play.
    pub(super) fn comes_up_waiting(&mut self) {
        if self.offline && self.resume.is_none() {
            // as it would be if it began now
            let count = self.queue.len();
            if let Some(index) = (0..count).map(|k| (self.queue_index + k) % count).find(|i| self.downloads.playable(self.queue[*i].id)) {
                self.go_to(index);
            }
        }
        let Some(track) = self.queue.get(self.queue_index).cloned() else { return self.stop_at_end() };
        let place = self.resume.filter(|(id, _)| *id == track.id);
        let interrupted = self.interrupted.filter(|id| place.is_some_and(|(song, _)| song == *id));
        self.duration = f64::from(track.duration);
        self.current = Some(track);
        self.forget_seek();
        self.waits_at(place.map_or(0.0, |(_, at)| at));
        self.interrupted = interrupted;
    }

    pub(super) fn sleep_label(&self) -> String {
        Sleep::label(self.sleep, Instant::now())
    }

    /// The entry in the menu of the settings button. A jam is paused for everybody, so there is no timer.
    pub(super) fn sleep_entry(&self, ui: &mut egui::Ui, label: &str) -> egui::Response {
        ui.add_enabled_ui(!self.in_jam(), |ui| {
            let entry = menu_item(ui, icons::MOON, label);
            let at = egui::pos2(entry.rect.right() - 14.0, entry.rect.center().y);
            ui::paint_icon(ui.painter(), at, icons::CARET_RIGHT, 12.0, look().text_dim, egui::FontFamily::Proportional);
            entry
        })
        .inner
    }

    /// A press beside the open list and its menu closes both, and is not for what lies there. The settings button
    /// closes them itself.
    pub(super) fn leaves_sleep_list(&mut self, ctx: &egui::Context, at: egui::Pos2) -> bool {
        let is_open = self.profile_menu_open && self.sleep_list_open;
        let is_own = || ctx.layer_id_at(at).is_some_and(|layer| [MENU, LIST].map(egui::Id::new).contains(&layer.id));
        if !is_open || is_own() || self.rects.profile_menu_button.is_some_and(|button| button.contains(at)) {
            return false;
        }
        self.profile_menu_open = false;
        true
    }

    /// The list of the entry, beside the `menu` or over it where the window is too narrow. The answer is where it is.
    pub(super) fn sleep_list(&mut self, ctx: &egui::Context, menu: Rect, entry: &egui::Response) -> Option<Rect> {
        if entry.clicked() {
            self.sleep_list_open = !self.sleep_list_open;
        } else if let Some(at) = ctx.input(|i| i.pointer.interact_pos().filter(|_| i.pointer.any_pressed())) {
            // on another entry of the menu
            self.sleep_list_open &= entry.rect.contains(at) || ctx.layer_id_at(at).is_none_or(|layer| layer.id != egui::Id::new(MENU));
        }
        if !self.sleep_list_open || self.in_jam() {
            return None;
        }
        let l = look();
        let window = ctx.screen_rect();
        let width = LIST_WIDTH + 18.0;
        let fits_right = menu.right() + 4.0 + width <= window.right();
        let is_left = !fits_right && (menu.left() - 4.0 - width >= window.left() || menu.center().x > window.center().x);
        let (x, side) = if is_left { (menu.left() - 4.0, egui::Align::Max) } else { (menu.right() + 4.0, egui::Align::Min) };
        let mut choice = None;
        let area = egui::Area::new(egui::Id::new(LIST))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2([side, egui::Align::Min]))
            .fixed_pos(egui::pos2(x, entry.rect.top() - 9.0))
            .constrain_to(window)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).fill(l.panel_solid).corner_radius(l.round(14.0)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                    ui.set_width(LIST_WIDTH);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    menu_scroll((window.height() - 48.0).max(0.0)).show(ui, |ui| {
                        // the timer can end while the list is open
                        if self.sleep.is_none() {
                            ui.skip_ahead_auto_ids(1);
                        } else if menu_item(ui, icons::X, "Turn off").clicked() {
                            choice = Some(None);
                        }
                        for minutes in [15, 30, 45, 60] {
                            if menu_item(ui, icons::CLOCK, &format!("{minutes} minutes")).clicked() {
                                choice = Some(Some(Sleep::At(Instant::now() + Duration::from_secs(minutes * 60))));
                            }
                        }
                        if menu_item(ui, icons::MUSIC_NOTE, "End of the song").clicked() {
                            choice = Some(Some(Sleep::AfterSong));
                        }
                    });
                });
            });
        // a click on the menu has put that on top
        ctx.move_to_top(area.response.layer_id);
        if let Some(sleep) = choice {
            self.profile_menu_open = false;
            self.set_sleep(sleep);
        }
        Some(area.response.rect)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use eframe::egui::{self, pos2, vec2, Event, Modifiers, Rect, Vec2};

    use super::super::jam::tests::in_jam;
    use super::super::pieces::tests::{only, WINDOW};
    use super::super::test_app::{song, Drawn, TestApp};
    use super::super::tests::Evening;
    use super::{minutes_until, Sleep, FADE};
    use crate::app::App;
    use crate::audio::{AudioCmd, AudioEv};
    use crate::config::RepeatMode;
    use crate::net::{Cmd, Ev};
    use crate::relief_gl::State;
    use crate::system::SysEvent;
    use crate::theme::files::FLOOD;
    use crate::theme::read::read;
    use crate::transition::TransitionMode;

    const MINUTE: Duration = Duration::from_secs(60);

    fn frames(test: &mut TestApp, count: usize) -> Drawn {
        (1..count).for_each(|_| drop(test.frame(vec![])));
        test.frame(vec![])
    }

    impl Evening {
        /// What the engine was told about what sounds.
        fn told(&mut self) -> Vec<String> {
            let named = |cmd| match cmd {
                AudioCmd::FadeOut(over) => Some(format!("fade out over {} s", over.as_secs())),
                AudioCmd::EndFade => Some("end the fade".into()),
                AudioCmd::Pause => Some("pause".into()),
                AudioCmd::Toggle => Some("toggle".into()),
                AudioCmd::Halt => Some("halt".into()),
                AudioCmd::Seek(to) => Some(format!("seek {to}")),
                AudioCmd::SetVolume(volume) => Some(format!("volume {volume}")),
                AudioCmd::Load { track, .. } => Some(format!("load {}", track.id)),
                AudioCmd::Preload { track, .. } => Some(format!("preload {}", track.id)),
                AudioCmd::ClearPreload => Some("clear".into()),
                _ => None,
            };
            self.asked.try_iter().filter_map(named).collect()
        }

        fn is_due(&mut self) {
            let now = Instant::now();
            self.test.app.set_sleep(Some(Sleep::At(now)));
            self.test.app.look_at_sleep(now);
        }

        /// Song 2 of 4 at 100 s, and its fade has begun.
        fn falling_asleep() -> Self {
            let mut evening = Self::under_way();
            evening.is_due();
            assert_eq!(evening.told(), ["fade out over 15 s"]);
            evening
        }

        /// The song that loads fails: in the engine, or before that at TIDAL.
        fn is_refused_by(&mut self, is_answered: bool) {
            let track_id = self.test.app.loading.expect("a song to load");
            if is_answered {
                self.is_answered(track_id);
            }
            self.commands();
            self.told();
            if is_answered {
                self.say(vec![AudioEv::Error { message: "none".into(), is_lost: false }]);
            } else {
                self.test.events.send(Ev::StreamFailed { track_id, message: "none".into(), is_lost: false }).unwrap();
                self.test.frame(vec![]);
            }
        }

        fn timer(&self) -> (Option<Sleep>, bool) {
            (self.test.app.sleep, self.test.app.fades_to_sleep)
        }

        #[track_caller]
        fn waits_with(&mut self, id: u64, at: f64) {
            for _ in 0..3 {
                self.test.frame(vec![]);
            }
            assert_eq!((self.now(), self.timer()), ((id, false, true, at), (None, false)));
            assert!(self.requests().is_empty() && self.told().iter().all(|told| !told.contains("load")), "nothing loads by itself");
            assert_eq!(self.test.app.duration, 200.0);
            self.test.app.toggle_play();
            assert_eq!(self.requests(), [id]);
            assert_eq!((self.now(), self.test.app.start_seek), ((id, true, false, at), Some(at)), "Play goes on there");
        }
    }

    #[test]
    fn the_music_fades_and_pauses_when_the_time_is_up() {
        let mut evening = Evening::under_way();
        let now = Instant::now();
        let volume = evening.test.app.cfg.volume;
        evening.test.app.set_sleep(Some(Sleep::At(now + 30 * MINUTE)));
        assert_eq!(evening.message(), Some("The music stops in 30 minutes"));
        evening.test.app.look_at_sleep(now + 29 * MINUTE);
        evening.plays_to(150.0);
        assert!(evening.told().iter().all(|told| told.contains("load")));

        evening.test.app.look_at_sleep(now + 30 * MINUTE);
        evening.test.app.look_at_sleep(now + 30 * MINUTE + FADE / 2);
        assert_eq!(evening.told(), ["fade out over 15 s"]);
        evening.plays_to(160.0);
        assert_eq!((evening.now(), evening.test.app.cfg.volume), ((2, true, false, 160.0), volume), "it plays until the fade is over");
        evening.commands();
        evening.say(vec![AudioEv::Paused(true)]);
        assert_eq!((evening.now(), evening.timer()), ((2, false, false, 160.0), (None, false)));
        assert!(evening.commands().iter().any(|cmd| matches!(cmd, Cmd::DropClaim)));

        evening.test.app.toggle_play();
        evening.say(vec![AudioEv::Paused(false)]);
        assert_eq!((evening.told(), evening.now()), (vec!["toggle".to_string()], (2, true, false, 160.0)));
    }

    #[test]
    fn a_new_choice_replaces_the_old_one() {
        let mut evening = Evening::under_way();
        let now = Instant::now();
        evening.test.app.set_sleep(Some(Sleep::At(now + 15 * MINUTE)));
        evening.test.app.set_sleep(Some(Sleep::AfterSong));
        assert_eq!(evening.message(), Some("The music stops after this song"));
        evening.test.app.look_at_sleep(now + 20 * MINUTE);
        assert_eq!((evening.timer(), evening.told()), ((Some(Sleep::AfterSong), false), vec![]));
        evening.test.app.toast = None;
        evening.test.app.set_sleep(None);
        assert_eq!((evening.timer(), evening.message()), ((None, false), None));
        // during the fade
        for next in [None, Some(Sleep::AfterSong), Some(Sleep::At(now + 60 * MINUTE))] {
            let mut evening = Evening::falling_asleep();
            evening.test.app.set_sleep(next);
            assert_eq!((evening.timer(), evening.told()), ((next, false), vec!["end the fade".to_string()]));
        }
    }

    #[test]
    fn nothing_happens_to_paused_music() {
        let mut evening = Evening::under_way();
        evening.say(vec![AudioEv::Paused(true)]);
        evening.is_due();
        assert!(evening.told().is_empty());
        assert_eq!((evening.now(), evening.timer()), ((2, false, false, 100.0), (None, false)));

        // nothing has looked at the timer since, and now the desktop asks for music
        let mut evening = Evening::under_way();
        evening.say(vec![AudioEv::Paused(true)]);
        evening.test.app.set_sleep(Some(Sleep::At(Instant::now().checked_sub(MINUTE).unwrap())));
        evening.test.app.system.ask(SysEvent::Play);
        evening.test.frame(vec![]);
        evening.say(vec![AudioEv::Paused(false)]);
        assert_eq!((evening.told(), evening.timer()), (vec!["toggle".to_string()], (None, false)));

        // a song that waits for Play
        let mut evening = Evening::under_way();
        evening.say(vec![AudioEv::OutputFailed]);
        evening.is_due();
        assert!(evening.told().is_empty());
        evening.waits_with(2, 100.0);
    }

    #[test]
    fn any_touch_during_the_fade_ends_it() {
        type Touch = (&'static str, fn(&mut App), &'static [&'static str]);
        let touches: [Touch; 21] = [
            ("play or pause", App::toggle_play, &["pause"]),
            ("a seek", |app| app.seek(20.0), &["seek 20"]),
            ("ten seconds on", |app| app.seek_by(10.0), &["seek 110"]),
            ("next", |app| app.advance(false), &["halt"]),
            ("next, after the last song", |app| (app.queue_index = 3, app.advance(false)).1, &[]),
            ("previous, to the start", App::previous, &["seek 0"]),
            ("previous", |app| (app.position = 1.0, app.previous()).1, &["halt"]),
            ("a song of a list", |app| app.play_tracks(vec![song(8), song(9)], 1, None), &["halt"]),
            ("a song of the queue", |app| app.queue_jump(3), &["halt"]),
            ("the volume", |app| app.set_volume(0.4), &["volume 0.4"]),
            ("mute", App::toggle_mute, &["volume 0"]),
            ("Play from outside", |app| app.system.ask(SysEvent::Play), &[]),
            ("Pause from outside", |app| app.system.ask(SysEvent::Pause), &["pause"]),
            ("either from outside", |app| app.system.ask(SysEvent::Toggle), &["pause"]),
            ("next from outside", |app| app.system.ask(SysEvent::Next), &["halt"]),
            ("previous from outside", |app| app.system.ask(SysEvent::Previous), &["seek 0"]),
            ("a seek from outside", |app| app.system.ask(SysEvent::SeekTo(30.0)), &["seek 30"]),
            ("the volume from outside", |app| app.system.ask(SysEvent::SetVolume(0.4)), &["volume 0.4"]),
            ("the command for the volume", |app| app.ipc_message("volume 40"), &["volume 0.4"]),
            ("the command for mute", |app| app.ipc_message("mute"), &["volume 0"]),
            ("the command for play", |app| app.ipc_message("play-pause"), &["pause"]),
        ];
        for (what, touch, then) in touches {
            let mut evening = Evening::falling_asleep();
            touch(&mut evening.test.app);
            evening.test.frame(vec![]);
            assert_eq!(evening.timer(), (None, false), "{what}");
            let told = evening.told();
            let ends = told.iter().filter(|told| *told == "end the fade").count();
            let of_the_next = |told: &str| told.contains("load") || told == "clear";
            let others: Vec<&str> = told.iter().map(String::as_str).filter(|told| *told != "end the fade" && !of_the_next(told)).collect();
            assert_eq!((ends, &*others), (1, then), "{what}");
            // a pause comes first: the volume does not come back for it
            assert!(*then != ["pause"] || told[0] == "pause", "{what}: {told:?}");
            evening.test.app.look_at_sleep(Instant::now() + 60 * MINUTE);
            assert!(evening.told().iter().all(|told| told.contains("load")), "{what}");
        }
    }

    #[test]
    fn other_buttons_leave_the_fade_alone() {
        let mut evening = Evening::falling_asleep();
        evening.test.app.toggle_shuffle();
        evening.test.app.set_repeat(RepeatMode::All);
        evening.test.app.queue_insert(song(9), true);
        evening.test.frame(vec![]);
        assert!(evening.timer().1 && evening.told().iter().all(|told| told.contains("load") || told == "clear"));
    }

    #[test]
    fn a_song_that_loads_does_not_start_after_it() {
        let mut evening = Evening::under_way();
        evening.test.app.queue_jump(3);
        evening.requests();
        evening.told();
        evening.is_due();
        assert_eq!(evening.told(), ["halt"]);
        evening.is_answered(4);
        evening.waits_with(4, 0.0);

        // the engine has it already
        let mut evening = Evening::under_way();
        evening.test.app.queue_jump(3);
        evening.is_answered(4);
        evening.is_due();
        evening.starts(4, false);
        evening.requests();
        assert_eq!(evening.told().last().map(String::as_str), Some("halt"));
        evening.waits_with(4, 0.0);

        // it broke off, and is loaded again
        let mut evening = Evening::under_way();
        evening.breaks_off(60.0);
        evening.is_due();
        evening.requests();
        evening.waits_with(2, 60.0);
        evening.is_answered(2);
        evening.begins();
        evening.breaks_off(60.0);
        assert_eq!(evening.requests(), [2], "one more try");
    }

    #[test]
    fn a_song_that_breaks_off_during_the_fade_waits_at_its_place() {
        let mut evening = Evening::falling_asleep();
        evening.breaks_off(104.0);
        evening.waits_with(2, 104.0);
        for (is_saved, is_lost) in [(false, true), (true, false)] {
            let mut evening = Evening::falling_asleep();
            evening.say(vec![AudioEv::BrokeOff { track_id: 2, at: 104.0, message: "gone".into(), is_saved, is_lost }]);
            assert_eq!((evening.now().1, evening.timer()), (false, (None, false)), "saved: {is_saved}");
            assert!(evening.requests().is_empty());
        }
        let mut evening = Evening::falling_asleep();
        evening.say(vec![AudioEv::OutputFailed]);
        evening.waits_with(2, 100.0);
    }

    #[test]
    fn the_next_song_goes_on_with_the_fade() {
        let mut evening = Evening::falling_asleep();
        evening.starts(3, true);
        assert_eq!((evening.now(), evening.timer().1), ((3, true, false, 0.0), true));
        evening.say(vec![AudioEv::Paused(true)]);
        assert_eq!((evening.now(), evening.timer()), ((3, false, false, 0.0), (None, false)));
        // it was not there in time
        let mut evening = Evening::falling_asleep();
        evening.say(vec![AudioEv::Ended]);
        evening.waits_with(3, 0.0);
    }

    #[test]
    fn the_end_of_the_song_is_not_mixed() {
        for mode in [TransitionMode::Off, TransitionMode::Crossfade, TransitionMode::Mix] {
            for is_there in [false, true] {
                let mut evening = Evening::under_way();
                evening.test.app.cfg.set_transition(mode);
                if is_there {
                    evening.test.events.send(Ev::Stream { track_id: 3, info: crate::model::StreamInfo::default(), preload: true }).unwrap();
                }
                evening.plays_to(110.0);
                assert!(evening.test.app.preload.is_some());
                assert_eq!(evening.told(), if is_there { vec!["preload 3"] } else { vec![] }, "{mode:?}");
                evening.test.app.set_sleep(Some(Sleep::AfterSong));
                evening.plays_to(120.0);
                assert_eq!((evening.test.app.preload, evening.told()), (None, vec!["clear".to_string()]), "{mode:?}");
                evening.commands();
                evening.test.events.send(Ev::Stream { track_id: 3, info: crate::model::StreamInfo::default(), preload: true }).unwrap();
                for position in [130.0, 190.0, 199.0] {
                    evening.plays_to(position);
                }
                assert!(evening.told().is_empty(), "{mode:?}");
                assert!(evening.commands().iter().all(|cmd| !matches!(cmd, Cmd::ResolveTrack { .. })), "{mode:?}");
                assert_eq!(evening.now(), (2, true, false, 199.0));
                evening.say(vec![AudioEv::Ended]);
                evening.waits_with(3, 0.0);
            }
        }
        // turned off again
        let mut evening = Evening::under_way();
        evening.test.app.set_sleep(Some(Sleep::AfterSong));
        evening.plays_to(120.0);
        evening.test.app.set_sleep(None);
        evening.plays_to(130.0);
        assert!(evening.test.app.preload.is_some());
    }

    #[test]
    fn the_next_song_waits_at_its_start() {
        type Case = (&'static str, RepeatMode, Option<[usize; 4]>, usize, u64);
        let cases: [Case; 9] = [
            ("the next one", RepeatMode::Off, None, 1, 3),
            ("shuffled", RepeatMode::Off, Some([2, 1, 0, 3]), 1, 1),
            ("this song repeats", RepeatMode::One, None, 1, 2),
            ("this song repeats, shuffled", RepeatMode::One, Some([2, 1, 0, 3]), 1, 2),
            ("this song repeats, and is the last one", RepeatMode::One, None, 3, 4),
            ("all repeat", RepeatMode::All, None, 1, 3),
            ("all repeat, after the last one", RepeatMode::All, None, 3, 1),
            ("all repeat, after the last one, shuffled", RepeatMode::All, Some([2, 0, 3, 1]), 1, 3),
            ("after the last one", RepeatMode::Off, None, 3, 4),
        ];
        for (what, repeat, order, index, next) in cases {
            let mut evening = Evening::under_way();
            let app = &mut evening.test.app;
            app.queue_jump(index);
            app.cfg.repeat = repeat;
            if let Some(order) = order {
                (app.cfg.shuffle, app.shuffle_order) = (true, order.to_vec());
                app.shuffle_pos = order.iter().position(|i| *i == index).unwrap();
            }
            evening.is_answered(index as u64 + 1);
            evening.begins();
            evening.test.app.set_sleep(Some(Sleep::AfterSong));
            evening.plays_to(200.0);
            evening.commands();
            evening.told();
            evening.say(vec![AudioEv::Ended]);
            let app = &evening.test.app;
            assert_eq!(app.queue[app.queue_index].id, next, "{what}");
            assert!(!app.shuffled() || app.shuffle_order[app.shuffle_pos] == app.queue_index, "{what}");
            assert_eq!(app.cfg.last_track.as_ref().map(|track| track.id), Some(next), "{what}");
            evening.waits_with(next, 0.0);
        }
    }

    #[test]
    fn the_radio_does_not_wake_anybody() {
        let mut evening = Evening::under_way();
        evening.test.app.queue_jump(3);
        evening.is_answered(4);
        evening.begins();
        evening.test.app.set_sleep(Some(Sleep::AfterSong));
        evening.told();
        evening.say(vec![AudioEv::Ended]);
        evening.test.app.radio_for = Some(4);
        evening.test.events.send(Ev::Radio { track_id: 4, tracks: vec![song(11), song(12)] }).unwrap();
        evening.test.frame(vec![]);
        assert_eq!(evening.test.app.queue.len(), 6);
        evening.commands();
        evening.waits_with(4, 0.0);
    }

    #[test]
    fn without_a_connection_the_next_song_that_plays_waits() {
        let mut evening = Evening::under_way();
        evening.test.app.downloads.sign_in(1);
        evening.test.app.downloads.save(&song(4), &[0; 100]);
        evening.test.app.offline = true;
        evening.test.app.set_sleep(Some(Sleep::AfterSong));
        evening.say(vec![AudioEv::Ended]);
        assert_eq!((evening.now(), evening.timer()), ((4, false, true, 0.0), (None, false)));
        evening.told();
        evening.test.app.toggle_play();
        assert_eq!(evening.told(), ["halt", "load 4"]);
    }

    #[test]
    fn a_song_that_cannot_go_on_is_over() {
        for is_saved in [false, true] {
            let mut evening = Evening::under_way();
            evening.test.app.set_sleep(Some(Sleep::AfterSong));
            if !is_saved {
                evening.breaks_off(150.0);
                assert_eq!((evening.requests(), evening.timer().0), (vec![2], Some(Sleep::AfterSong)), "it is not over yet");
                evening.is_answered(2);
                evening.begins();
            }
            evening.commands();
            evening.told();
            evening.say(vec![AudioEv::BrokeOff { track_id: 2, at: 150.0, message: "gone".into(), is_saved, is_lost: false }]);
            evening.waits_with(3, 0.0);
        }
        // the second try does not even begin
        for is_answered in [false, true] {
            let mut evening = Evening::under_way();
            evening.test.app.set_sleep(Some(Sleep::AfterSong));
            evening.breaks_off(150.0);
            evening.is_refused_by(is_answered);
            evening.waits_with(3, 0.0);
        }
    }

    #[test]
    fn a_song_that_never_began_leaves_the_timer_to_the_next_one() {
        type Start = (&'static str, fn(&mut App));
        let starts: [Start; 2] = [
            ("a song of the queue", |app| app.queue_jump(2)),
            ("a song that waited at its start", |app| {
                app.go_to(2);
                app.fades_to_sleep = true;
                app.comes_up_waiting();
                app.set_sleep(Some(Sleep::AfterSong));
                app.toggle_play();
            }),
        ];
        for (what, start) in starts {
            for is_answered in [false, true] {
                let mut evening = Evening::under_way();
                evening.test.app.set_sleep(Some(Sleep::AfterSong));
                start(&mut evening.test.app);
                assert_eq!(evening.test.app.loading, Some(3), "{what}");
                evening.is_refused_by(is_answered);
                assert_eq!((evening.test.app.loading, evening.timer()), (Some(4), (Some(Sleep::AfterSong), false)), "{what}");
            }
        }
    }

    #[test]
    fn a_skip_keeps_the_timer_for_the_next_song() {
        let mut evening = Evening::under_way();
        evening.test.app.set_sleep(Some(Sleep::AfterSong));
        evening.test.app.advance(false);
        evening.is_answered(3);
        evening.begins();
        evening.plays_to(150.0);
        evening.test.app.seek(20.0);
        evening.test.app.set_volume(0.3);
        evening.plays_to(199.0);
        assert_eq!(evening.timer(), (Some(Sleep::AfterSong), false));
        evening.requests();
        evening.told();
        evening.say(vec![AudioEv::Ended]);
        evening.waits_with(4, 0.0);
    }

    #[test]
    fn a_jam_has_none() {
        let (mut test, _ops) = in_jam(3);
        for sleep in [Sleep::AfterSong, Sleep::At(Instant::now())] {
            test.app.set_sleep(Some(sleep));
            assert!(test.app.sleep.is_none() && test.app.toast.is_none());
        }
        for sleep in [Sleep::AfterSong, Sleep::At(Instant::now() + MINUTE)] {
            let mut evening = Evening::under_way();
            evening.test.app.set_sleep(Some(sleep));
            evening.test.app.join_silent_jam();
            assert_eq!(evening.timer(), (None, false));
        }
        let mut evening = Evening::falling_asleep();
        evening.test.app.join_silent_jam();
        assert_eq!((evening.timer(), &*evening.told()[0]), ((None, false), "end the fade"));
    }

    #[test]
    fn signing_out_ends_it() {
        for sleep in [Sleep::AfterSong, Sleep::At(Instant::now() + MINUTE)] {
            let mut evening = Evening::under_way();
            evening.test.app.set_sleep(Some(sleep));
            evening.test.app.logout();
            assert_eq!(evening.timer(), (None, false));
        }
        let mut evening = Evening::falling_asleep();
        evening.test.app.logout();
        assert_eq!(evening.timer(), (None, false));
    }

    const BOARD: &str = include_str!("../../examples/themes/board.toml");
    const THEMES: [&str; 3] = ["Glass", "Flood", "Board"];
    const LENGTHS: [&str; 4] = ["15 minutes", "30 minutes", "45 minutes", "60 minutes"];

    /// A page with songs, and the menu of the settings button.
    fn menu(theme: &str, window: Vec2) -> TestApp {
        let mut test = TestApp::new(window);
        match theme {
            "Flood" => test.app.cfg.theme = FLOOD.into(),
            "Board" => test.pick(read(BOARD).unwrap_or_else(|problem| panic!("{problem}"))),
            _ => {}
        }
        test.app.stage.painter.set_state(State::Works);
        test.wait_for_fonts();
        test.open_songs(9);
        test.app.profile_menu_open = true;
        frames(&mut test, 10);
        test
    }

    #[track_caller]
    fn area(test: &TestApp, name: &'static str) -> Rect {
        test.ctx.memory(|memory| memory.area_rect(name)).unwrap_or_else(|| panic!("no {name}"))
    }

    /// The entry of the menu, once it is scrolled to.
    #[track_caller]
    fn entry(test: &mut TestApp, text: &str) -> Rect {
        for _ in 0..30 {
            if let [found] = frames(test, 2).texts(text)[..] {
                return found;
            }
            let menu = area(test, "profile_menu");
            let wheel = Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -20.0), modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved(menu.center()), wheel]);
        }
        panic!("no \"{text}\"");
    }

    /// Opens the list at the entry with this text.
    #[track_caller]
    fn open_list(test: &mut TestApp, text: &str) -> Drawn {
        test.app.profile_menu_open = true;
        let at = entry(test, text).center();
        test.click(at);
        frames(test, 3)
    }

    #[test]
    fn the_menu_sets_and_ends_the_timer() {
        let sizes = [vec2(480.0, 300.0), vec2(700.0, 500.0), vec2(1080.0, 720.0), vec2(1440.0, 900.0)];
        for (theme, window) in THEMES.into_iter().flat_map(|theme| sizes.map(|size| (theme, size))) {
            let what = format!("{theme}, {window:?}");
            let mut test = menu(theme, window);
            let state = |test: &TestApp| {
                let app = &test.app;
                (app.current.as_ref().map(|song| song.id), app.loading, app.position, app.now_open, app.open_playlist.as_ref().map(|list| list.uuid.clone()), app.drawer.is_some())
            };
            let before = state(&test);

            let drawn = open_list(&mut test, "Sleep timer");
            let list = area(&test, "sleep_timer");
            assert!(Rect::from_min_size(pos2(0.0, 0.0), window).contains_rect(list), "{what}: {list:?}");
            let rows: Vec<Rect> = LENGTHS.iter().chain(&["End of the song"]).map(|text| only(&drawn, text)).collect();
            assert!(rows.windows(2).all(|rows| rows[0].bottom() < rows[1].top()) && rows.iter().all(|row| list.contains_rect(*row)), "{what}: {rows:?}");
            assert!(!drawn.contains("Turn off"), "{what}");

            test.click(rows[1].center());
            assert!(!test.app.profile_menu_open && !frames(&mut test, 3).contains("45 minutes"), "{what}: a choice closes it");
            let Some(Sleep::At(at)) = test.app.sleep else { panic!("{what}: {:?}", test.app.sleep) };
            assert!((29..=30).contains(&at.duration_since(Instant::now()).as_secs().div_ceil(60)), "{what}");

            let drawn = open_list(&mut test, "Sleep timer · 30 min");
            let off = only(&drawn, "Turn off");
            assert!(off.bottom() < only(&drawn, "15 minutes").top(), "{what}");
            test.click(only(&drawn, "End of the song").center());
            assert_eq!(test.app.sleep, Some(Sleep::AfterSong), "{what}");

            let drawn = open_list(&mut test, "Sleep timer · end of the song");
            let label = entry(&mut test, "Sleep timer · end of the song");
            assert!(label.right() < area(&test, "profile_menu").right() - 24.0, "{what}: {label:?}");
            test.click(only(&drawn, "Turn off").center());
            assert!(test.app.sleep.is_none() && !test.app.profile_menu_open, "{what}");
            assert_eq!(state(&test), before, "{what}: what lies below the menu got a click");
        }
    }

    #[test]
    fn a_press_beside_the_list_only_closes_the_menu() {
        for theme in THEMES {
            let mut test = menu(theme, WINDOW);
            let song = only(&test.frame(vec![]), "Song 1").center();
            open_list(&mut test, "Sleep timer");
            test.click(song);
            assert_eq!((test.app.profile_menu_open, test.app.loading), (false, None), "{theme}");
            test.click(song);
            assert_eq!(test.app.loading, Some(1), "{theme}: the next click counts again");
            open_list(&mut test, "Sleep timer");
            let list = area(&test, "sleep_timer");
            for at in [list.left_top() + vec2(3.0, 20.0), list.center_bottom() - vec2(0.0, 3.0)] {
                test.click(at);
                assert!(test.app.profile_menu_open && test.app.sleep.is_none(), "{theme}: the edge of the list");
            }
        }
    }

    #[test]
    fn the_list_goes_with_its_menu() {
        let mut test = menu("Glass", WINDOW);
        assert!(open_list(&mut test, "Sleep timer").contains("15 minutes"));
        assert!(!open_list(&mut test, "Sleep timer").contains("15 minutes"), "a second click closes it");
        assert!(test.app.profile_menu_open);

        open_list(&mut test, "Sleep timer");
        let head = entry(&mut test, "Alex").center();
        test.click(head);
        assert!(test.app.profile_menu_open && !frames(&mut test, 2).contains("15 minutes"));

        open_list(&mut test, "Sleep timer");
        test.app.profile_menu_open = false;
        test.frame(vec![]);
        test.app.profile_menu_open = true;
        assert!(!frames(&mut test, 3).contains("15 minutes"), "it is closed when the menu opens the next time");
    }

    #[test]
    fn a_jam_shows_the_entry_and_does_not_open_it() {
        let (mut test, _ops) = in_jam(3);
        let drawn = open_list(&mut test, "Sleep timer");
        assert!(!drawn.contains("15 minutes") && test.app.profile_menu_open && test.app.sleep.is_none());
        // it was open when the jam began
        let mut test = menu("Glass", WINDOW);
        open_list(&mut test, "Sleep timer");
        test.app.join_silent_jam();
        assert!(!frames(&mut test, 3).contains("15 minutes"));
    }

    #[test]
    fn the_entry_counts_down() {
        let mut test = menu("Glass", WINDOW);
        let now = Instant::now();
        for (left, label) in [
            (22 * MINUTE + Duration::from_secs(30), "Sleep timer · 23 min"),
            (22 * MINUTE + Duration::from_secs(1), "Sleep timer · 23 min"),
            (2 * MINUTE - Duration::from_secs(1), "Sleep timer · 2 min"),
            (Duration::from_secs(30), "Sleep timer · 1 min"),
        ] {
            test.app.sleep = Some(Sleep::At(now + left));
            entry(&mut test, label);
        }
        assert_eq!(minutes_until(now + 30 * MINUTE, now), 30);
        // while the music fades
        test.app.is_due_now();
        assert!(test.app.fades_to_sleep);
        entry(&mut test, "Sleep timer · 1 min");

        // the menu is closed, and the timer takes no frame of its own
        let repaint = |sleep| {
            let mut test = menu("Glass", WINDOW);
            test.app.profile_menu_open = false;
            test.app.playing = false;
            test.app.sleep = sleep;
            frames(&mut test, 30).repaint
        };
        assert_eq!(repaint(Some(Sleep::At(now + 20 * MINUTE))), repaint(None));
    }

    impl App {
        fn is_due_now(&mut self) {
            let now = Instant::now();
            (self.playing, self.sleep) = (true, Some(Sleep::At(now)));
            self.look_at_sleep(now);
        }
    }

    #[test]
    fn it_ends_behind_a_hidden_window() {
        let mut evening = Evening::under_way();
        evening.test.app.set_sleep(Some(Sleep::At(Instant::now() + 30 * MINUTE)));
        let Evening { test, asked, .. } = &mut evening;
        test.reopen(|test| {
            test.app.turn_closed();
            assert!(!test.app.fades_to_sleep);
            test.app.sleep = Some(Sleep::At(Instant::now()));
            test.app.turn_closed();
            assert!(test.app.fades_to_sleep);
        });
        assert!(asked.try_iter().any(|cmd| matches!(cmd, AudioCmd::FadeOut(FADE))));
        evening.say(vec![AudioEv::Paused(true)]);
        assert_eq!((evening.now(), evening.timer()), ((2, false, false, 100.0), (None, false)));
    }
}
