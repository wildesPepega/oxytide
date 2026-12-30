//! The menu of a song in the queue, in the list and on the covers of the queue level.

use std::time::Duration;

use eframe::egui::menu::{BarState, MenuRoot};
use eframe::egui::{self, Event, Id, PointerButton, RawInput, Response};

use super::more::{shows_context_menu, CONTEXT_MENU};
use super::Drawer;
use crate::app::{track_menu, App, InQueue, TrackAction, TrackCtx};
use crate::jam::room::EntryId;
use crate::model::Track;
use crate::theme::{popup_look, with_look};
use crate::ui;

/// It does not belong to its row or cover, which can move away or become the current song while it is open.
pub struct QueueMenu {
    resp: Response,
    song: Track,
    /// `None` for the current song, whose menu is the usual one.
    queued: Option<Queued>,
    is_on_cover: bool,
    /// When the list or the row of covers was last drawn.
    pass: u64,
}

struct Queued {
    entry: Option<EntryId>,
    /// The queue up to this song, unless it belongs to a jam. It tells two copies of a song apart.
    songs: Vec<u64>,
    /// [`InQueue::was_played`]
    was_played: bool,
    /// [`InQueue::shown`]
    shown: [bool; 4],
}

fn open_root(ctx: &egui::Context, id: Id) -> Option<MenuRoot> {
    let bar = BarState::load(ctx, Id::new(CONTEXT_MENU));
    bar.as_ref().filter(|root| root.id == id).cloned()
}

impl App {
    /// `index` is that in the queue, or `None` for the current song.
    pub(super) fn open_queue_menu(&mut self, resp: Response, song: Track, index: Option<usize>, is_on_cover: bool) {
        let ctx = resp.ctx.clone();
        let Some(at) = ctx.input(|input| input.pointer.interact_pos()) else { return };
        // in a jam the room can be at a later song than the one that is heard
        let queued = index.filter(|index| *index != self.queue_index).map(|index| {
            let was_played = self.place_of(index) < self.place();
            Queued {
                entry: self.jam_entry_at(index),
                songs: if self.in_jam() { Vec::new() } else { self.queue.iter().take(index + 1).map(|song| song.id).collect() },
                was_played,
                shown: self.what_works(index, was_played),
            }
        });
        let mut bar = BarState::load(&ctx, Id::new(CONTEXT_MENU));
        **bar = Some(MenuRoot::new(at, resp.id));
        bar.store(&ctx, Id::new(CONTEXT_MENU));
        self.queue_menu = Some(QueueMenu { resp, song, queued, is_on_cover, pass: ctx.cumulative_pass_nr() });
    }

    /// As in [`InQueue::shown`].
    fn what_works(&self, index: usize, was_played: bool) -> [bool; 4] {
        let (place, now, last) = (self.place_of(index), self.place(), self.queue.len().saturating_sub(1));
        let is_other = index != self.queue_index;
        [is_other, was_played || place > now + 1, was_played || place > now && place < last, is_other]
    }

    /// `None` if the song is not in the queue any more.
    fn index_of(&self, queued: &Queued) -> Option<usize> {
        if self.in_jam() {
            return (0..self.queue.len()).find(|index| queued.entry.is_some() && self.jam_entry_at(*index) == queued.entry);
        }
        let is_same = queued.songs.len() <= self.queue.len() && queued.songs.iter().zip(&self.queue).all(|(id, song)| *id == song.id);
        queued.songs.len().checked_sub(1).filter(|_| is_same)
    }

    /// The list or the row of covers is there. The menu closes without it.
    pub(super) fn keep_queue_menu(&mut self, ctx: &egui::Context, is_on_cover: bool) {
        if let Some(menu) = self.queue_menu.as_mut().filter(|menu| menu.is_on_cover == is_on_cover) {
            menu.pass = ctx.cumulative_pass_nr();
        }
    }

    /// The next click, the wheel and Escape belong to what has opened over the queue.
    pub(in crate::app) fn leave_covered_queue(&mut self, ctx: &egui::Context) {
        let has_popup = self.settings_open || self.mix_editor.is_some() || self.dialog.is_some() || self.rects.menu_open || self.profile_menu_open;
        let is_covered = has_popup || matches!(self.drawer, Some(Drawer::Text | Drawer::Credits));
        if is_covered || shows_context_menu(ctx) {
            self.row_drag = None;
        }
        if self.queue_menu.take_if(|menu| is_covered || menu.is_on_cover && self.drawer.is_some()).is_some() {
            Self::close_context_menu(ctx);
        }
    }

    pub(super) fn queue_menu_holds_row(&self, ctx: &egui::Context) -> bool {
        self.queue_menu.as_ref().is_some_and(|menu| menu.is_on_cover && open_root(ctx, menu.resp.id).is_some())
    }

    /// After everything that songs of the queue are shown in.
    pub(in crate::app) fn queue_menu_ui(&mut self, ctx: &egui::Context) {
        let Some(menu) = self.queue_menu.take() else { return };
        let mut action = None;
        if self.show_queue_menu(ctx, &menu, &mut action) {
            self.queue_menu = Some(menu);
        } else {
            // the row that it held goes on
            ui::repaint_in(ctx, Duration::ZERO);
        }
        if let Some((song, action)) = action {
            self.apply_track_action(song, action);
        }
    }

    /// Whether it stays open.
    fn show_queue_menu(&self, ctx: &egui::Context, menu: &QueueMenu, action: &mut Option<(Track, TrackAction)>) -> bool {
        let Some(root) = open_root(ctx, menu.resp.id).filter(|_| menu.pass == ctx.cumulative_pass_nr()) else { return false };
        let in_queue = match &menu.queued {
            Some(queued) => {
                let Some(index) = self.index_of(queued) else { return false };
                Some(InQueue { index, was_played: queued.was_played, shown: queued.shown, works: self.what_works(index, queued.was_played) })
            }
            None => None,
        };
        let list = in_queue.is_none().then(|| self.list_in_menu()).flatten();
        let tracks = TrackCtx { is_picked: None, playing_list: list.as_deref(), liked: &self.liked_ids, playlists: &self.playlists, playing: self.playing, bars: self.viz, downloads: &self.downloads, offline: self.offline, lrclib_off: self.cfg.songs_without_lrclib(), lrclib_shown: self.song_of_lrclib(), remove_at: None, can_move: false, last: 0, drags: false, list: None, in_queue, nth: None, next: None, notes: None, rows: self.rows };
        let liked = self.liked_ids.contains(&menu.song.id);
        let (answer, _) = root.show(&menu.resp, |ui| with_look(popup_look(), || track_menu(ui, &menu.song, liked, &tracks, action)));
        if answer.is_close() {
            Self::close_context_menu(ctx);
        }
        !answer.is_close()
    }

    /// A press beside the menu only closes it: egui would also give the click to what lies there. The wheel does not
    /// move the covers below either.
    pub(in crate::app) fn shield_queue_menu(&mut self, ctx: &egui::Context, input: &mut RawInput) {
        let mut root = self.queue_menu.as_ref().and_then(|menu| open_root(ctx, menu.resp.id));
        let is_on_cover = self.queue_menu.as_ref().is_some_and(|menu| menu.is_on_cover);
        let mut pointer = ctx.pointer_latest_pos();
        input.events.retain(|event| match event {
            Event::PointerMoved(at) => {
                pointer = Some(*at);
                true
            }
            Event::PointerButton { pos, button, pressed: true, .. } => {
                let is_closed = root.take_if(|root| !root.menu_state.read().area_contains(*pos)).is_some();
                if is_closed {
                    Self::close_context_menu(ctx);
                }
                if *button != PointerButton::Primary {
                    return true;
                }
                self.is_press_spent = is_closed;
                !is_closed
            }
            Event::PointerButton { button: PointerButton::Primary, pressed: false, .. } => !std::mem::take(&mut self.is_press_spent),
            Event::MouseWheel { .. } if is_on_cover => root.as_ref().is_none_or(|root| pointer.is_some_and(|at| root.menu_state.read().area_contains(at))),
            _ => true,
        });
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{pos2, vec2, Event, Key, Modifiers, PointerButton, Pos2, Rect, Shape, TouchDeviceId, TouchId, TouchPhase, Vec2};

    use super::super::detail::tests::play;
    use super::super::queue::tests::{drawer, order, panel, settled, BOTH};
    use super::super::queue_level::tests::{button, drag, frames, in_flood, is_removed, jamming, left_of, level, many, on_cover, plays, press_queue, queue, queue_of, rest, scroll};
    use super::super::tests::{glass, only, WINDOW};
    use super::super::Drawer;
    use crate::app::jam::tests::joins;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::{App, Dialog, SettingsTab};
    use crate::jam::room::Op;
    use crate::theme::read::read;
    use crate::timeline::{Level, Wish};

    const NOTHING_LEFT: &str = "No more tracks in the queue.";
    const BOARD: &str = include_str!("../../../examples/themes/board.toml");
    const OF_QUEUE: [&str; 5] = ["Play", "Play next", "Add to queue", "Move to the end", "Remove from queue"];

    /// The entries of the menu that are about the queue, from top to bottom.
    fn entries(drawn: &Drawn) -> Vec<(String, Rect)> {
        let mut found: Vec<(String, Rect)> = drawn.shapes.iter().filter_map(|clipped| {
            let Shape::Text(shape) = &clipped.shape else { return None };
            let label = shape.galley.text().split_once("  ")?.1;
            OF_QUEUE.contains(&label).then(|| (label.to_owned(), shape.visual_bounding_rect()))
        }).collect();
        found.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
        found
    }

    fn labels(drawn: &Drawn) -> Vec<String> {
        entries(drawn).into_iter().map(|(label, _)| label).collect()
    }

    fn opens(test: &mut TestApp, at: Pos2) -> Drawn {
        test.press(at, PointerButton::Secondary);
        frames(test, 3)
    }

    #[track_caller]
    fn choose(test: &mut TestApp, label: &str) {
        let drawn = test.frame(vec![]);
        let found = entries(&drawn).into_iter().find(|(own, _)| own == label);
        test.click(found.unwrap_or_else(|| panic!("no {label} in {:?}", labels(&drawn))).1.center());
        frames(test, 2);
    }

    fn row(test: &mut TestApp, id: u64, nth: usize) -> Pos2 {
        test.frame(vec![]).texts(&format!("Song {id}"))[nth].center()
    }

    fn escape() -> Vec<Event> {
        vec![Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]
    }

    const USUAL: [&str; 3] = ["Play", "Play next", "Add to queue"];

    #[test]
    fn the_menu_of_a_queued_song() {
        // the place of the cover, and what its menu has. The second song is the current one.
        let cases: [(usize, &[&str]); 5] = [
            (0, &["Play", "Play next", "Add to queue", "Remove from queue"]),
            (1, &USUAL),
            (2, &["Play", "Move to the end", "Remove from queue"]),
            (3, &["Play", "Play next", "Move to the end", "Remove from queue"]),
            (4, &["Play", "Play next", "Remove from queue"]),
        ];
        for (place, wanted) in cases {
            let mut test = queue_of(&[1, 2, 3, 4, 5]);
            let at = on_cover(&test, place);
            let drawn = opens(&mut test, at);
            assert_eq!(labels(&drawn), wanted, "cover {place}");
            assert!(drawn.contains("Add to playlist") && drawn.contains("Go to album") && drawn.contains("Share"));
        }
        for open in BOTH {
            for (id, wanted) in [(2, &["Play", "Move to the end", "Remove from queue"][..]), (3, cases[3].1), (5, cases[4].1)] {
                let mut test = open((1..=5).collect());
                let at = row(&mut test, id, 0);
                let drawn = opens(&mut test, at);
                assert_eq!(labels(&drawn), wanted, "row of {id}");
                assert!(drawn.contains("Add to playlist") && drawn.contains("Go to album") && drawn.contains("Share"));
            }
        }
    }

    #[test]
    fn the_current_song_keeps_its_menu() {
        for open in BOTH {
            let mut test = open((1..=5).collect());
            let heading = only(&test.frame(vec![]), "Now playing");
            let at = test.frame(vec![]).texts("Song 1").into_iter().find(|at| at.top() > heading.top() && at.left() >= heading.left()).unwrap().center();
            assert_eq!(labels(&opens(&mut test, at)), USUAL);
            choose(&mut test, "Add to queue");
            assert_eq!(order(&test), [1, 2, 3, 4, 5, 1]);
        }
        let mut test = queue_of(&[1, 2, 3, 4]);
        let at = on_cover(&test, 1);
        opens(&mut test, at);
        play(&mut test, 3);
        assert_eq!(labels(&frames(&mut test, 30)), USUAL);
        choose(&mut test, "Add to queue");
        assert_eq!(queue(&test), [1, 2, 3, 4, 2], "it stays with its song");
    }

    #[test]
    fn each_entry_acts_on_its_song() {
        // song 7 is there twice, and this is about the second one
        let cases: [(&str, &[u64], usize); 4] = [
            ("Play", &[1, 7, 3, 7, 5], 3),
            ("Play next", &[1, 7, 7, 3, 5], 0),
            ("Move to the end", &[1, 7, 3, 5, 7], 0),
            ("Remove from queue", &[1, 7, 3, 5], 0),
        ];
        for (label, wanted, index) in cases {
            for open in BOTH {
                let mut test = open(vec![1, 7, 3, 7, 5]);
                let at = row(&mut test, 7, 1);
                opens(&mut test, at);
                choose(&mut test, label);
                assert_eq!((order(&test), test.app.queue_index), (wanted.to_vec(), index), "{label} in the list");
                assert_eq!(test.app.undo_queue(), label != "Play");
            }
            let mut test = queue_of(&[1, 7, 3, 7, 5]);
            test.app.queue_index = 0;
            test.app.current = Some(song(1));
            frames(&mut test, 400);
            let at = on_cover(&test, 3);
            opens(&mut test, at);
            choose(&mut test, label);
            assert_eq!((queue(&test), test.app.queue_index), (wanted.to_vec(), index), "{label} on a cover");
        }
    }

    #[test]
    fn a_shuffled_queue_is_changed_in_the_order_it_plays_in() {
        for (label, wanted) in [("Play next", [4, 1, 5, 2, 3]), ("Move to the end", [4, 1, 2, 3, 5])] {
            let mut test = panel(1..=5);
            test.app.cfg.shuffle = true;
            (test.app.shuffle_order, test.app.shuffle_pos, test.app.queue_index) = (vec![3, 0, 1, 4, 2], 1, 0);
            let at = row(&mut test, 5, 0);
            opens(&mut test, at);
            choose(&mut test, label);
            assert_eq!(order(&test), wanted, "{label}");
            assert!(queue(&test).into_iter().eq(1..=5));
        }
    }

    #[test]
    fn a_song_before_the_current_one_is_played_and_removed() {
        for (label, wanted, now) in [("Play", vec![1, 2, 3, 4], (0, 1)), ("Remove from queue", vec![2, 3, 4], (0, 2))] {
            let mut test = queue_of(&[1, 2, 3, 4]);
            let at = on_cover(&test, 0);
            opens(&mut test, at);
            choose(&mut test, label);
            let (index, id, _) = plays(&test);
            assert_eq!((queue(&test), (index, id)), (wanted, now), "{label}");
        }
    }

    #[test]
    fn a_song_that_was_played_can_be_added_once_more() {
        // what plays when it is chosen, and the queue after "Play next"
        for (now, next) in [(2, [1, 2, 1, 3, 4]), (3, [1, 2, 3, 1, 4]), (1, [1, 1, 2, 3, 4])] {
            for (label, wanted) in [("Play next", next), ("Add to queue", [1, 2, 3, 4, 1])] {
                let mut test = queue_of(&[1, 2, 3, 4]);
                let at = on_cover(&test, 0);
                let before = entries(&opens(&mut test, at));
                play(&mut test, now);
                assert_eq!(entries(&frames(&mut test, 30)), before);
                choose(&mut test, label);
                assert_eq!((queue(&test), test.app.queue_index), (wanted.to_vec(), now as usize - 1), "{label}, song {now} plays");
                assert!(test.app.undo_queue());
            }
        }
    }

    #[test]
    fn the_menu_stays_with_its_song() {
        // the song after the next one
        for label in ["Play", "Remove from queue"] {
            for open in BOTH {
                let mut test = open((1..=5).collect());
                let at = row(&mut test, 3, 0);
                let before = entries(&opens(&mut test, at));
                test.app.advance(false);
                assert_eq!(entries(&settled(&mut test)), before, "{label}: nothing moves under the pointer");
                choose(&mut test, label);
                let wanted = if label == "Play" { ((1..=5).collect(), 2) } else { (vec![1, 2, 4, 5], 1) };
                assert_eq!((order(&test), test.app.queue_index), wanted, "{label}");
            }
            let mut test = queue_of(&[1, 2, 3, 4, 5]);
            let at = on_cover(&test, 3);
            let before = entries(&opens(&mut test, at));
            play(&mut test, 3);
            assert_eq!(entries(&frames(&mut test, 60)), before, "{label}: on a cover");
            choose(&mut test, label);
            let wanted = if label == "Play" { (vec![1, 2, 3, 4, 5], 3) } else { (vec![1, 2, 3, 5], 2) };
            assert_eq!((queue(&test), test.app.queue_index), wanted, "{label}: on a cover");
        }
    }

    #[test]
    fn once_the_song_of_the_menu_plays_the_entries_do_nothing() {
        for label in ["Play", "Play next", "Move to the end", "Remove from queue"] {
            for open in BOTH {
                let mut test = open((1..=5).collect());
                let at = row(&mut test, 3, 0);
                let before = entries(&opens(&mut test, at));
                test.app.advance(false);
                test.app.advance(false);
                assert_eq!(entries(&settled(&mut test)), before);
                let steps = test.app.queue_steps.newest();
                test.app.position = 50.0;
                choose(&mut test, label);
                assert!(test.app.position >= 50.0, "{label} starts the song anew");
                assert_eq!((order(&test), test.app.queue_index, test.app.queue_steps.newest()), ((1..=5).collect(), 2, steps), "{label}");
            }
        }
    }

    #[test]
    fn a_menu_goes_with_its_song() {
        type Change = fn(&mut TestApp);
        let changes: [(&str, &[u64], Change); 4] = [
            ("the song before it goes", &[1, 2, 3, 4, 5], |test| test.app.queue_remove(2)),
            ("it goes itself", &[1, 2, 3, 4, 5], |test| test.app.queue_remove(3)),
            ("a twin comes to its place", &[1, 2, 3, 7, 7], |test| test.app.queue_remove(2)),
            ("another queue", &[1, 2, 3, 4, 5], |test| test.app.play_tracks((11..=15).map(song).collect(), 0, None)),
        ];
        for (what, ids, change) in changes {
            let mut list = panel(ids.iter().copied());
            let at = row(&mut list, ids[3], 0);
            let mut covers = queue_of(ids);
            let on = on_cover(&covers, 3);
            for (test, at) in [(&mut list, at), (&mut covers, on)] {
                assert!(!labels(&opens(test, at)).is_empty());
                change(test);
                assert_eq!(labels(&frames(test, 3)), [""; 0], "{what}");
                assert!(!super::super::shows_context_menu(&test.ctx));
            }
        }
        // songs that autoplay adds do not matter
        let mut test = panel(1..=5);
        let at = row(&mut test, 4, 0);
        opens(&mut test, at);
        test.app.queue.push(song(9));
        frames(&mut test, 3);
        choose(&mut test, "Remove from queue");
        assert_eq!(order(&test), [1, 2, 3, 5, 9]);
    }

    #[test]
    fn a_menu_goes_with_its_list() {
        let mut test = drawer(1..=5);
        let at = row(&mut test, 3, 0);
        assert!(!labels(&opens(&mut test, at)).is_empty());
        test.app.drawer = None;
        assert_eq!(labels(&settled(&mut test)), [""; 0]);

        let mut test = queue_of(&[1, 2, 3, 4]);
        let at = on_cover(&test, 2);
        assert!(!labels(&opens(&mut test, at)).is_empty());
        test.app.now_open = false;
        assert_eq!(labels(&frames(&mut test, 200)), [""; 0]);
    }

    #[test]
    fn in_a_jam_the_menu_asks_the_room() {
        for (label, is_asked) in [
            ("Play", (|op| matches!(op, Op::PlayEntry { entry: (_, 4), .. })) as fn(&Op) -> bool),
            ("Play next", |op| matches!(op, Op::Move { entry: (_, 4), after: crate::jam::room::After::Current })),
            ("Move to the end", |op| matches!(op, Op::Move { entry: (_, 4), after: crate::jam::room::After::Entry((_, 5)) })),
            ("Remove from queue", |op| matches!(op, Op::Remove { entry: (_, 4) })),
        ] {
            // the menu stays with its entry when one before it goes
            for goes in [false, true] {
                let mut test = TestApp::new(WINDOW);
                test.app.queue_open = true;
                let mut ops = joins(&mut test, &[1, 2, 3, 4, 5], Some(2));
                settled(&mut test);
                let at = row(&mut test, 4, 0);
                opens(&mut test, at);
                if goes {
                    is_removed(&mut test, 1);
                    settled(&mut test);
                }
                ops();
                choose(&mut test, label);
                let asked = ops();
                assert!(asked.len() == 1 && is_asked(&asked[0]), "{label}, goes: {goes}: {asked:?}");
            }
        }
        let (mut test, mut ops) = jamming();
        let at = on_cover(&test, 2);
        opens(&mut test, at);
        is_removed(&mut test, 3);
        assert_eq!(labels(&frames(&mut test, 3)), [""; 0]);
        assert!(ops().is_empty());
    }

    #[test]
    fn a_right_press_neither_drags_nor_plays() {
        let other = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        let mut test = many(20);
        let (at, before) = (on_cover(&test, 4), left_of(&test, 5).unwrap());
        test.frame(vec![Event::PointerMoved(at)]);
        test.frame(vec![other(at, true)]);
        for way in [-40.0, -90.0] {
            test.frame(vec![Event::PointerMoved(at + vec2(way, 0.0))]);
        }
        test.frame(vec![other(at - vec2(90.0, 0.0), false)]);
        assert!((left_of(&test, 5).unwrap() - before).abs() < 1.0);
        assert_eq!((plays(&test), queue(&test).len()), ((1, 2, true), 20));

        let mut test = panel(1..=6);
        let (at, end) = (row(&mut test, 2, 0), row(&mut test, 5, 0));
        test.frame(vec![Event::PointerMoved(at)]);
        test.frame(vec![other(at, true)]);
        test.frame(vec![Event::PointerMoved(end)]);
        test.frame(vec![other(end, false)]);
        frames(&mut test, 3);
        assert_eq!((order(&test), test.app.queue_index), ((1..=6).collect(), 0));
    }

    #[test]
    fn a_finger_that_rests_opens_the_menu() {
        let touch = |phase, pos| Event::Touch { device_id: TouchDeviceId(0), id: TouchId(0), phase, pos, force: None };
        let mut list = panel(1..=6);
        let at = row(&mut list, 3, 0);
        let mut covers = queue_of(&[1, 2, 3, 4, 5]);
        let on = on_cover(&covers, 3);
        for (test, at) in [(&mut list, at), (&mut covers, on)] {
            let before = test.app.queue_index;
            test.frame(vec![Event::PointerMoved(at)]);
            test.frame([vec![touch(TouchPhase::Start, at)], button(at, true)].concat());
            assert_eq!(labels(&frames(test, 90)).len(), 4);
            test.frame([vec![touch(TouchPhase::End, at)], button(at, false), vec![Event::PointerGone]].concat());
            assert_eq!((labels(&frames(test, 30)).len(), test.app.queue_index), (4, before));
        }
    }

    #[test]
    fn an_open_menu_holds_the_row() {
        let mut test = many(20);
        let (at, before) = (on_cover(&test, 4), left_of(&test, 6).unwrap());
        opens(&mut test, at);
        let beside = pos2(at.x - 200.0, 400.0);
        for delta in [vec2(-90.0, 0.0), vec2(0.0, 90.0)] {
            for over in [beside, test.app.stage.scene.as_ref().unwrap().area.left_center() + vec2(9.0, 0.0)] {
                test.frame(scroll(over, delta, Modifiers::NONE));
                frames(&mut test, 30);
                assert!((left_of(&test, 6).unwrap() - before).abs() < 1.0, "{delta}");
            }
        }
        assert_eq!(level(&test), Some(Level::Queue));
        play(&mut test, 3);
        frames(&mut test, 600);
        assert!((left_of(&test, 6).unwrap() - before).abs() < 12.0, "the next song: {before}, {:?}", left_of(&test, 6));
        let steps = |test: &mut TestApp| (0..120).map(|_| (test.frame(vec![]), left_of(test, 6).unwrap()).1).collect::<Vec<_>>();
        test.frame(escape());
        let way = steps(&mut test);
        assert!(way.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 15.0), "it glides: {way:?}");
        assert!((way[119] - before).abs() > 50.0, "then it goes on");
    }

    #[test]
    fn an_open_menu_draws_nothing_anew() {
        for open in [panel as fn(_) -> TestApp, |ids: std::ops::RangeInclusive<u64>| queue_of(&ids.collect::<Vec<_>>())] {
            let mut test = open(1..=6);
            (test.app.playing, test.app.finished) = (false, true);
            let calm = frames(&mut test, 400).repaint;
            let at = if test.app.now_open { on_cover(&test, 3) } else { row(&mut test, 3, 0) };
            assert!(!labels(&opens(&mut test, at)).is_empty());
            assert_eq!(frames(&mut test, 400).repaint, calm);
        }
    }

    #[test]
    fn a_press_beside_the_menu_only_closes_it() {
        for way in [0.0, -120.0] {
            let mut test = many(20);
            let (at, beside, before) = (on_cover(&test, 5), on_cover(&test, 3), left_of(&test, 5).unwrap());
            opens(&mut test, at);
            let end = drag(&mut test, beside, way);
            test.frame(button(end, false));
            assert_eq!((labels(&frames(&mut test, 3)), plays(&test)), (vec![], (1, 2, true)));
            assert!((left_of(&test, 5).unwrap() - before).abs() < 1.0);
            let beside = on_cover(&test, 3);
            test.click(beside);
            assert_eq!(plays(&test), (3, 4, true), "the next click counts");
        }
        for open in BOTH {
            let mut test = open((1..=9).collect());
            let (at, above) = (row(&mut test, 6, 0), row(&mut test, 3, 0));
            for beside in [above, pos2(300.0, 300.0)] {
                opens(&mut test, at);
                test.click(beside);
                assert_eq!((labels(&frames(&mut test, 3)), test.app.queue_index), (vec![], 0));
                assert!(test.app.queue_open || test.app.drawer == Some(Drawer::Queue));
            }
            opens(&mut test, at);
            assert_eq!(labels(&opens(&mut test, above)).len(), 4, "a right click opens another one");
            choose(&mut test, "Play");
            assert_eq!(test.app.queue_index, 2);
        }
    }

    #[test]
    fn what_covers_the_queue_closes_the_menu() {
        type Cover = (&'static str, fn(&mut App), fn(&App) -> bool);
        let covers: [Cover; 5] = [
            ("the settings", |app| app.settings_open = true, |app| app.settings_open),
            ("a dialog", |app| app.dialog = Some(Dialog::Create { text: String::new() }), |app| app.dialog.is_some()),
            ("the profile menu", |app| app.profile_menu_open = true, |app| app.profile_menu_open),
            ("the credits", |app| app.open_drawer(Drawer::Credits), |app| app.drawer == Some(Drawer::Credits)),
            ("the list", |app| app.open_drawer(Drawer::Queue), |app| app.drawer.is_some()),
        ];
        for (what, cover, is_covered) in covers {
            for on_covers in [false, true] {
                if what == "the list" && !on_covers {
                    continue;
                }
                let mut test = if on_covers { queue_of(&[1, 2, 3, 4]) } else { panel(1..=6) };
                let at = if on_covers { on_cover(&test, 2) } else { row(&mut test, 3, 0) };
                assert!(!labels(&opens(&mut test, at)).is_empty());
                cover(&mut test.app);
                assert_eq!(labels(&test.frame(vec![])), [""; 0], "{what}");
                assert!(!super::super::shows_context_menu(&test.ctx) && is_covered(&test.app), "{what}");
                test.frame(escape());
                assert!(!is_covered(&test.app), "Escape is for {what}");
            }
        }
    }

    #[test]
    fn the_settings_get_the_first_click_after_the_menu() {
        for on_covers in [false, true] {
            let mut test = if on_covers { queue_of(&[1, 2, 3, 4]) } else { panel(1..=6) };
            let at = if on_covers { on_cover(&test, 2) } else { row(&mut test, 3, 0) };
            opens(&mut test, at);
            let key = |key, pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::COMMAND };
            test.frame(vec![key(Key::Comma, true)]);
            test.frame(vec![key(Key::Comma, false)]);
            let system = frames(&mut test, 60).texts("System")[0].center();
            test.click(system);
            assert!(test.app.settings_open && test.app.settings_tab == SettingsTab::System);
        }
    }

    #[test]
    fn escape_closes_the_menu_and_nothing_else() {
        let mut list = drawer(1..=5);
        let at = row(&mut list, 3, 0);
        let mut covers = queue_of(&[1, 2, 3, 4]);
        let on = on_cover(&covers, 2);
        for (test, at) in [(&mut list, at), (&mut covers, on)] {
            opens(test, at);
            let before = (test.app.drawer, test.app.now_open);
            test.frame(escape());
            assert_eq!((labels(&frames(test, 3)), test.app.drawer, test.app.now_open), (vec![], before.0, before.1));
            test.frame(escape());
            assert_ne!((test.app.drawer, test.app.now_open), before);
        }
    }

    fn at_queue_level(window: Vec2, ids: &[u64]) -> TestApp {
        let mut test = in_flood();
        test.window = window;
        (test.app.queue, test.app.queue_index, test.app.current) = (ids.iter().copied().map(song).collect(), 0, Some(song(ids[0])));
        test.app.now_open = true;
        rest(&mut test);
        test.app.stage.view.wish(Wish::Level(Level::Queue));
        rest(&mut test);
        test
    }

    #[test]
    fn the_list_opens_from_the_queue_level() {
        let windows = [vec2(300.0, 300.0), vec2(400.0, 300.0), vec2(480.0, 300.0), vec2(640.0, 400.0), vec2(899.0, 600.0), vec2(960.0, 600.0), WINDOW, vec2(2560.0, 1440.0)];
        for window in windows {
            for (ids, length) in [(&[1, 2, 3, 4][..], 200), (&[1], 200), (&[1], 5), (&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], 200)] {
                let what = format!("{window}, {} songs of {length} s", ids.len());
                let mut test = at_queue_level(window, ids);
                test.app.duration = f64::from(length);
                let drawn = rest(&mut test);
                assert_eq!(level(&test), Some(Level::Queue), "{what}");
                let list = only(&drawn, "List");
                let screen = Rect::from_min_size(Pos2::ZERO, window);
                let beside: Vec<Rect> = ["Clear", NOTHING_LEFT].iter().flat_map(|text| drawn.texts(text)).collect();
                let times: Vec<Rect> = ["0:00", "1:40", "3:20", "0:05"].iter().flat_map(|text| drawn.containing(text)).collect();
                let levels = super::super::tests::place(&test, "levels");
                assert_eq!((beside.len(), drawn.contains("Clear")), (1, ids.len() > 1), "{what}");
                assert!(screen.contains_rect(list) && screen.contains_rect(beside[0]), "{what}: {list}, {beside:?}");
                assert!(!times.is_empty());
                for other in beside.iter().chain(&times).chain([&levels]) {
                    assert!(!list.intersects(*other) && (*other == beside[0] || !beside[0].intersects(*other)), "{what}: {list}, {beside:?}, {other}");
                }
                if ids.len() > 1 {
                    assert!((beside[0].left() - list.right() - 16.0).abs() < 1.5, "{what}: {list}, {beside:?}");
                }
                for (_, cover) in &test.app.stage.drawn {
                    assert!(!list.expand(4.0).contains(cover.center) && !beside[0].expand(4.0).contains(cover.center), "{what}: over the middle of a cover");
                }
                test.click(list.center());
                assert_eq!((test.app.drawer, test.app.now_open, plays(&test).0), (Some(Drawer::Queue), true, 0), "{what}");
                rest(&mut test);
                test.frame(escape());
                rest(&mut test);
                assert_eq!((test.app.drawer, level(&test)), (None, Some(Level::Queue)), "{what}");
            }
        }
    }

    #[test]
    fn a_second_click_on_list_closes_it() {
        let mut test = at_queue_level(WINDOW, &[1, 2, 3, 4]);
        let list = only(&test.frame(vec![]), "List").center();
        test.click(list);
        frames(&mut test, 30);
        test.click(list);
        assert_eq!((test.app.drawer, queue(&test).len(), plays(&test).0), (None, 4, 0));
    }

    #[test]
    fn a_queue_that_is_gone_has_no_list_button() {
        let mut test = at_queue_level(WINDOW, &[1]);
        test.app.queue.clear();
        assert!(!rest(&mut test).texts("List").iter().any(|_| true));
    }

    #[test]
    fn a_queue_beside_the_level_needs_no_list_button() {
        let text = include_str!("../../theme/flood.toml").replacen("relief   relief   relief   relief\n", "relief   relief   relief   queue\n", 1);
        let mut test = in_flood();
        test.pick(read(&text).unwrap());
        test.app.now_open = true;
        rest(&mut test);
        test.app.stage.view.wish(Wish::Level(Level::Queue));
        let drawn = rest(&mut test);
        assert_eq!((level(&test), test.app.queue_is_in_drawer()), (Some(Level::Queue), false));
        assert!(drawn.contains("Clear") && !drawn.contains("List"));
    }

    #[test]
    fn glass_and_board_have_no_list_button() {
        for theme in [None, Some(BOARD)] {
            let mut test = glass();
            test.step = 1.0 / 60.0;
            if let Some(text) = theme {
                test.pick(read(text).unwrap());
            }
            test.app.now_open = true;
            rest(&mut test);
            test.app.stage.view.wish(Wish::Level(Level::Queue));
            assert!(rest(&mut test).texts("List").is_empty());
        }
        let mut test = in_flood();
        press_queue(&mut test);
        assert!(test.frame(vec![]).contains("List"));
    }
}
