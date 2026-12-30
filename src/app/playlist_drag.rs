//! Songs of the user's own playlists, dragged to another place as in the queue.

use std::sync::Arc;

use eframe::egui::scroll_area::ScrollAreaOutput;
use eframe::egui::{self, CursorIcon, Ui};

use super::pieces::{scroll_at_edges, shows_context_menu, Held, RowPlaces};
use super::{App, ListSort, OpenPlaylist, LIKED_UUID};
use crate::model::{Entry, Track};

/// The mouse button went down on a song of the open playlist.
pub(super) struct SongDrag {
    uuid: String,
    from: usize,
    tracks: Arc<Vec<Track>>,
    held: Held,
}

impl App {
    /// Whether the open list is a playlist of the user's own, shown in its own order.
    pub(super) fn can_move_songs(&self, open: &OpenPlaylist) -> bool {
        let is_whole = self.list_order.by == ListSort::Original && self.list_filter.trim().is_empty() && open.tracks.len() > 1;
        is_whole && !self.offline && !self.is_selecting() && open.uuid != LIKED_UUID && self.owns(&open.uuid)
    }

    pub(super) fn press_song(&mut self, ctx: &egui::Context, open: &OpenPlaylist, from: usize) {
        self.song_drag = Some(SongDrag { uuid: open.uuid.clone(), from, tracks: open.tracks.clone(), held: Held::new(ctx) });
        self.sought = None;
    }

    /// Before the rows are drawn. The answer is the place of the song that is dragged.
    pub(super) fn follow_song_drag(&mut self, ctx: &egui::Context, open: &OpenPlaylist, can_move: bool) -> Option<usize> {
        let drag = self.song_drag.as_mut()?;
        // a list that was loaded again can be the same
        let is_same = || Arc::ptr_eq(&drag.tracks, &open.tracks) || drag.tracks.iter().map(Entry::from).eq(open.tracks.iter().map(Entry::from));
        if !can_move || drag.uuid != open.uuid || !drag.held.is_shown(ctx) || !is_same() {
            self.song_drag = None;
            return None;
        }
        drag.tracks = open.tracks.clone();
        drag.held.follow(ctx);
        drag.held.is_moving.then_some(drag.from)
    }

    /// After the rows. A song that is let go moves.
    pub(super) fn show_song_drag(&mut self, ui: &Ui, rows: RowPlaces) {
        let Some(drag) = &self.song_drag else { return };
        let (is_down, is_released) = ui.input(|input| (input.pointer.primary_down(), input.pointer.primary_released()));
        let (from, to) = (drag.from, drag.held.is_moving.then(|| rows.show_target(ui, drag.held.pointer.y, drag.from)).flatten());
        if is_down && !is_released {
            return;
        }
        self.song_drag = None;
        if let Some(to) = to {
            self.move_in_playlist(from, to);
        }
    }

    /// The page scrolls while a song is dragged at its edge.
    pub(super) fn scroll_song_drag<R>(&self, ctx: &egui::Context, page: &mut ScrollAreaOutput<R>) {
        if let Some(drag) = self.song_drag.as_ref().filter(|drag| drag.held.is_moving && drag.held.is_shown(ctx)) {
            ctx.set_cursor_icon(CursorIcon::Grabbing);
            scroll_at_edges(ctx, page, drag.held.pointer.y);
        }
    }

    /// Whether the pointer scrolls the page when it is dragged. egui does not take that up again in the same press.
    pub(super) fn drags_page(&self, ctx: &egui::Context) -> bool {
        self.song_drag.as_ref().is_none_or(|drag| !drag.held.is_shown(ctx))
    }

    /// Something else lies over the list, or a menu is open.
    pub(super) fn leave_covered_song(&mut self, ctx: &egui::Context) {
        let is_covered = self.settings_open || self.mix_editor.is_some() || self.dialog.is_some() || self.rects.menu_open || self.profile_menu_open;
        if is_covered || !self.has_list_in_view() || shows_context_menu(ctx) {
            self.song_drag = None;
        }
    }

    /// The song stays where it is. Returns whether one was dragged.
    pub(super) fn end_song_drag(&mut self, ctx: &egui::Context) -> bool {
        self.song_drag.take().is_some_and(|drag| drag.held.is_moving && drag.held.is_shown(ctx))
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{pos2, vec2, CursorIcon, Event, Id, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, Shape, TouchDeviceId, TouchId, TouchPhase};

    use crate::app::pieces::tests::{flood, WINDOW};
    use crate::app::playlist_edit::undo_tests::{answer, changes, message, page, page_ids, presses_undo, tell, There};
    use crate::app::pieces::Drawer;
    use crate::app::test_app::{allocations, song, Drawn, TestApp};
    use crate::app::{App, Dialog, ListSort, LIKED_UUID};
    use crate::model::{Entry, Track};
    use crate::net::{Cmd, Ev};
    use crate::theme::files::{FLOOD, GLASS};
    use crate::transition::own::Own;
    use crate::transition::{Curve, Kind, Mix, Tempo, Voice};
    use crate::ui::icons;

    const TOP: &str = "Move to the top";
    const END: &str = "Move to the end";
    const THEMES: [&str; 2] = [GLASS, FLOOD];

    fn settled(test: &mut TestApp) -> Drawn {
        for _ in 0..12 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    fn with_in(theme: &str, ids: &[u64]) -> (TestApp, There) {
        let mut test = if theme == FLOOD { flood(WINDOW) } else { TestApp::new(WINDOW) };
        test.step = 1.0 / 64.0;
        let there = There::with(ids);
        test.open_songs(0);
        *test.songs() = there.tracks();
        settled(&mut test);
        changes(&mut test);
        (test, there)
    }

    fn with(ids: &[u64]) -> (TestApp, There) {
        with_in(GLASS, ids)
    }

    #[track_caller]
    fn row(test: &mut TestApp, text: &str) -> Pos2 {
        test.frame(vec![]).texts(text).first().unwrap_or_else(|| panic!("there is no \"{text}\"")).center()
    }

    fn title(test: &mut TestApp, id: u64) -> Pos2 {
        row(test, &format!("Song {id}"))
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
    }

    fn escape() -> Event {
        Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
    }

    /// Presses there and moves on. The mouse button stays down.
    fn drag(test: &mut TestApp, from: Pos2, to: Pos2) -> Drawn {
        for events in [vec![Event::PointerMoved(from)], vec![], vec![button(from, true)], vec![Event::PointerMoved(from.lerp(to, 0.5))], vec![Event::PointerMoved(to)]] {
            test.frame(events);
        }
        test.frame(vec![])
    }

    fn drops(test: &mut TestApp, at: Pos2) {
        test.frame(vec![button(at, false)]);
    }

    /// Drags the title of one song to `down` points below that of another.
    fn drags_to(test: &mut TestApp, from: u64, to: u64, down: f32) {
        let (start, end) = (title(test, from), title(test, to) + vec2(0.0, down));
        drag(test, start, end);
        drops(test, end);
    }

    /// The line where a song will go.
    fn lines(drawn: &Drawn) -> Vec<Rect> {
        let accent = crate::theme::look().accent;
        let rects = drawn.shapes.iter().filter_map(|clipped| if let Shape::Rect(shape) = &clipped.shape { Some(shape) } else { None });
        rects.filter(|shape| shape.fill == accent && shape.rect.height() < 3.0 && shape.rect.width() > 400.0).map(|shape| shape.rect).collect()
    }

    fn arrives(test: &mut TestApp, tracks: Vec<Track>) {
        tell(test, Ev::PlaylistTracks { uuid: "Morning".into(), tracks, stamp: None, whole: true, missing: Vec::new(), asked: u64::MAX });
    }

    fn handle(test: &mut TestApp, id: u64) -> Option<Pos2> {
        let at = title(test, id);
        test.frame(vec![Event::PointerMoved(at)]);
        let handles = test.frame(vec![]).texts(icons::DOTS_SIX_VERTICAL);
        handles.first().map(|rect| rect.center())
    }

    fn menu(test: &mut TestApp, id: u64) -> Drawn {
        let at = title(test, id);
        test.press(at, PointerButton::Secondary);
        settled(test)
    }

    #[test]
    fn a_song_is_dragged_to_another_place() {
        for (from, to, down, wanted, follows) in [
            (2, 4, 15.0, [1, 3, 4, 2, 5, 6], Some(5)),
            (2, 4, -15.0, [1, 3, 2, 4, 5, 6], Some(4)),
            (5, 2, -15.0, [1, 5, 2, 3, 4, 6], Some(2)),
            (3, 6, 60.0, [1, 2, 4, 5, 6, 3], None),
            (4, 1, -80.0, [4, 1, 2, 3, 5, 6], Some(1)),
        ] {
            for theme in THEMES {
                let (mut test, there) = with_in(theme, &[1, 2, 3, 4, 5, 6]);
                let before = there.list.clone();
                let (start, end) = (title(&mut test, from), title(&mut test, to) + vec2(0.0, down));
                let drawn = drag(&mut test, start, end);
                assert_eq!((lines(&drawn).len(), drawn.cursor), (1, CursorIcon::Grabbing), "{theme}, {from} to {to}");
                assert_eq!(page(&test), before, "it goes there when it is let go");
                drops(&mut test, end);
                assert_eq!(page_ids(&test), wanted, "{theme}, {from} to {to}");
                assert!(lines(&test.frame(vec![])).is_empty());
                let sent = changes(&mut test);
                let [Cmd::MoveInPlaylist { uuid, title, entries, before, order }] = &sent[..] else { panic!("{} changes", sent.len()) };
                assert_eq!((uuid.as_str(), title.as_str()), ("Morning", "Morning"));
                let entry = |id: u64| Entry { track_id: id, item_id: Some(format!("entry {}", id - 1).as_str().into()) };
                assert_eq!((entries, before), (&vec![entry(from)], &follows.map(entry)), "{theme}, {from} to {to}");
                assert_eq!(order.concat(), "entry 0entry 1entry 2entry 3entry 4entry 5", "the page before the move");
                assert_eq!(test.app.queue.len(), 4, "it is no click");
            }
        }
    }

    #[test]
    fn the_name_of_the_artist_drags_too() {
        for theme in THEMES {
            let (mut test, _) = with_in(theme, &[1, 2, 3, 4]);
            let (start, end) = (row(&mut test, "Artist 2"), title(&mut test, 4) + vec2(0.0, 40.0));
            drag(&mut test, start, end);
            drops(&mut test, end);
            settled(&mut test);
            assert_eq!(page_ids(&test), [1, 3, 4, 2], "{theme}");
        }
    }

    #[test]
    fn a_song_that_stays_is_no_change() {
        let (mut test, _) = with(&[1, 2, 3, 4]);
        let start = title(&mut test, 2);
        for to in [vec2(80.0, -20.0), vec2(80.0, 20.0)] {
            let drawn = drag(&mut test, start, start + to);
            assert!(lines(&drawn).is_empty(), "it goes nowhere");
            drops(&mut test, start + to);
            assert_eq!((page_ids(&test), test.app.queue_index), (vec![1, 2, 3, 4], 1));
            assert!(changes(&mut test).is_empty() && test.app.queue.len() == 4);
        }
    }

    #[test]
    fn the_dragged_row_is_faded_and_no_other_is_pointed_at() {
        let (mut test, _) = with(&[1, 2, 3, 4, 5]);
        let (start, end) = (title(&mut test, 2), title(&mut test, 4) + vec2(0.0, 8.0));
        let drawn = drag(&mut test, start, end);
        let opacity = |text: &str| {
            let is_it = |shape: &Shape| matches!(shape, Shape::Text(shape) if shape.galley.text() == text);
            let Some(Shape::Text(shape)) = drawn.shapes.iter().map(|clipped| &clipped.shape).find(|shape| is_it(shape)) else { panic!("no {text}") };
            shape.fallback_color.a()
        };
        assert!(opacity("Song 2") < opacity("Song 3") / 2);
        assert!(!drawn.contains(icons::PLAY) || drawn.texts(icons::PLAY).iter().all(|icon| (icon.center().y - end.y).abs() > 30.0));
        assert!(!drawn.contains(icons::DOTS_SIX_VERTICAL));
        assert!(test.app.hover.is_none(), "no song is loaded for a click");
    }

    #[test]
    fn a_click_still_plays() {
        for theme in THEMES {
            let (mut test, _) = with_in(theme, &[5, 6, 7]);
            let start = title(&mut test, 6);
            for events in [vec![Event::PointerMoved(start)], vec![], vec![button(start, true)], vec![Event::PointerMoved(start + vec2(0.0, 3.0))]] {
                test.frame(events);
            }
            drops(&mut test, start + vec2(0.0, 3.0));
            assert_eq!(test.app.queue.iter().map(|song| song.id).collect::<Vec<_>>(), [5, 6, 7], "{theme}");
            assert_eq!((test.app.queue_index, page_ids(&test)), (1, vec![5, 6, 7]));
            assert!(changes(&mut test).is_empty());
        }
    }

    #[test]
    fn escape_leaves_the_song() {
        for theme in THEMES {
            let ids: Vec<u64> = (1..=60).collect();
            let (mut test, _) = with_in(theme, &ids);
            let (start, end) = (title(&mut test, 2), title(&mut test, 5));
            drag(&mut test, start, end);
            assert!(lines(&test.frame(vec![escape()])).is_empty(), "{theme}");
            // the same press neither lifts it again nor scrolls the page
            let aside = end - vec2(0.0, 90.0);
            for pos in [end, start, aside] {
                assert!(lines(&test.frame(vec![Event::PointerMoved(pos)])).is_empty(), "{theme}");
            }
            drops(&mut test, aside);
            settled(&mut test);
            assert_eq!(title(&mut test, 2), start, "{theme}");
            assert_eq!(page_ids(&test), ids, "{theme}");
            assert!(changes(&mut test).is_empty() && test.app.open_playlist.is_some(), "{theme}");
        }
    }

    #[test]
    fn a_list_that_changes_ends_the_drag() {
        type Change = (&'static str, bool, fn(&mut TestApp, Vec<Track>));
        let changes_of_it: [Change; 9] = [
            ("the same songs", false, |test, tracks| arrives(test, tracks)),
            ("a song less", true, |test, mut tracks| {
                tracks.pop();
                arrives(test, tracks);
            }),
            ("another order", true, |test, mut tracks| {
                tracks.swap(3, 4);
                arrives(test, tracks);
            }),
            // the songs are the same, their entries are not
            ("two copies that change places", true, |test, mut tracks| {
                tracks.swap(0, 5);
                arrives(test, tracks);
            }),
            ("a removal", true, |test, _| assert!(test.app.remove_from_playlist(&[4]))),
            ("a filter", true, |test, _| test.app.list_filter = "song".into()),
            ("a sorting", true, |test, _| test.app.list_order = ListSort::Length.into()),
            ("no connection", true, |test, _| test.app.offline = true),
            ("another list", true, |test, _| test.app.open_playlist.as_mut().unwrap().uuid = "Evening".into()),
        ];
        for (what, ends, change) in changes_of_it {
            for later in [false, true] {
                let (mut test, there) = with(&[1, 2, 3, 4, 5, 1]);
                let (start, end) = (title(&mut test, 2), title(&mut test, 4) + vec2(0.0, 15.0));
                assert_eq!(lines(&drag(&mut test, start, end)).len(), 1);
                change(&mut test, there.tracks());
                if later {
                    test.frame(vec![]);
                    let drawn = test.frame(vec![Event::PointerMoved(end + vec2(0.0, 2.0))]);
                    assert_eq!(lines(&drawn).is_empty(), ends, "{what}");
                }
                drops(&mut test, end);
                let moved = changes(&mut test).iter().any(|cmd| matches!(cmd, Cmd::MoveInPlaylist { .. }));
                assert_eq!(moved, !ends, "{what}, later: {later}");
            }
        }
    }

    #[test]
    fn what_covers_the_page_ends_the_drag() {
        type Cover = (&'static str, fn(&mut App));
        let covers: [Cover; 7] = [
            ("the settings", |app| app.settings_open = true),
            ("a dialog", |app| app.dialog = Some(Dialog::Create { text: String::new() })),
            ("the profile menu", |app| app.profile_menu_open = true),
            ("the drawer", |app| app.open_drawer(Drawer::Credits)),
            ("the player", |app| app.now_open = true),
            ("the wall", |app| app.open_wall(crate::app::pieces::WallKind::Playlists)),
            ("another page", App::go_home),
        ];
        for (what, open) in covers {
            let (mut test, _) = with(&[1, 2, 3, 4, 5, 6]);
            let (start, end) = (title(&mut test, 2), title(&mut test, 5));
            assert_eq!(lines(&drag(&mut test, start, end)).len(), 1);
            open(&mut test.app);
            test.frame(vec![]);
            drops(&mut test, end);
            assert!(changes(&mut test).is_empty(), "{what}");
        }
    }

    #[test]
    fn the_undo_of_a_move_leaves_the_page_where_it_is() {
        let ids: Vec<u64> = (1..=60).collect();
        let (mut test, mut there) = with(&ids);
        let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -1200.0), modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved((test.window / 2.0).to_pos2()), wheel]);
        (0..5).for_each(|_| drop(settled(&mut test)));
        let drawn = test.frame(vec![]);
        let places = |drawn: &Drawn| ids.iter().filter_map(|id| Some((*id, drawn.texts(&format!("Song {id}")).first()?.center()))).filter(|(_, at)| at.y < 780.0).collect::<Vec<_>>();
        let before = places(&drawn);
        let first = before[0].0 as usize - 1;
        assert!(first > 5, "the page is scrolled: {before:?}");
        test.app.move_in_playlist(first, 59);
        answer(&mut test, &mut there);
        settled(&mut test);
        presses_undo(&mut test);
        assert_eq!(page_ids(&test), ids);
        assert_eq!(places(&settled(&mut test)), before);
    }

    #[test]
    fn a_move_is_undone() {
        for by_key in [false, true] {
            for (from, to, wanted) in [(1, 3, [1, 3, 2, 2, 4]), (3, 0, [2, 1, 2, 3, 4]), (3, 4, [1, 2, 3, 4, 2])] {
                let (mut test, mut there) = with(&[1, 2, 3, 2, 4]);
                let before = there.list.clone();
                let places: Vec<Pos2> = {
                    let drawn = test.frame(vec![]);
                    let mut places: Vec<Pos2> = [1, 2, 3, 4].iter().flat_map(|id| drawn.texts(&format!("Song {id}"))).map(|rect| rect.center()).filter(|at| at.y > 300.0 && at.y < 780.0).collect();
                    places.sort_by(|a, b| a.y.total_cmp(&b.y));
                    places
                };
                assert_eq!(places.len(), 5);
                let end = places[to] + vec2(0.0, if to > from { 15.0 } else { -15.0 });
                drag(&mut test, places[from], end);
                drops(&mut test, end);
                assert_eq!(page_ids(&test), wanted);
                assert!(!test.app.undo_playlist(), "TIDAL has not answered yet");
                answer(&mut test, &mut there);
                assert_eq!((page(&test), message(&test)), (there.list.clone(), "Moved in “Morning”"));
                if by_key {
                    presses_undo(&mut test);
                } else {
                    settled(&mut test);
                    let at = row(&mut test, "Undo");
                    test.click(at);
                }
                assert_eq!(page(&test), before, "{from} to {to}, at once");
                answer(&mut test, &mut there);
                assert_eq!((there.list, message(&test)), (before, "Moved in “Morning”"), "{from} to {to}");
                presses_undo(&mut test);
                assert!(changes(&mut test).is_empty(), "an undo is not undone");
            }
        }
    }

    #[test]
    fn the_menu_moves_to_the_top_and_to_the_end() {
        for (id, offers) in [(1, [false, true]), (3, [true, true]), (5, [true, false])] {
            for (n, label) in [TOP, END].into_iter().enumerate() {
                let (mut test, mut there) = with(&[1, 2, 3, 4, 5]);
                let drawn = menu(&mut test, id);
                assert_eq!([TOP, END].map(|label| drawn.contains(label)), offers, "song {id}");
                let Some(at) = drawn.containing(label).first().map(|rect| rect.center()) else { continue };
                test.click(at);
                let mut wanted: Vec<u64> = (1..=5).filter(|other| *other != id).collect();
                wanted.insert(if n == 0 { 0 } else { 4 }, id);
                assert_eq!(page_ids(&test), wanted, "song {id}: {label}");
                answer(&mut test, &mut there);
                assert_eq!(page(&test), there.list);
                assert!(!settled(&mut test).contains(label), "the menu is closed");
                presses_undo(&mut test);
                assert_eq!(page_ids(&test), [1, 2, 3, 4, 5]);
            }
        }
    }

    #[test]
    fn all_of_the_menu_can_be_reached() {
        for window in [vec2(760.0, 440.0), vec2(480.0, 300.0)] {
            let (mut test, _) = with(&(1..=30).collect::<Vec<_>>());
            test.window = window;
            settled(&mut test);
            let wheel = |down: f32| Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -down), modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved((window / 2.0).to_pos2()), wheel(700.0)]);
            (0..5).for_each(|_| drop(settled(&mut test)));
            let shown = test.frame(vec![]);
            let id = (3..30).find(|id| !shown.texts(&format!("Artist {id}")).is_empty()).expect("a row");
            let at = shown.texts(&format!("Artist {id}"))[0].center();
            test.press(at + vec2(60.0, 0.0), PointerButton::Secondary);
            let drawn = settled(&mut test);
            let place = drawn.containing("Add to queue")[0].center();
            let screen = Rect::from_min_size(Pos2::ZERO, window);
            let entries = ["Play next", TOP, END, "Remove from this playlist", "Go to artist", "Share"];
            let mut seen = entries.map(|entry| drawn.containing(entry).iter().any(|rect| screen.contains_rect(*rect)));
            test.frame(vec![Event::PointerMoved(place), wheel(400.0)]);
            (0..5).for_each(|_| drop(settled(&mut test)));
            let drawn = test.frame(vec![]);
            for (seen, entry) in seen.iter_mut().zip(entries) {
                *seen |= drawn.containing(entry).iter().any(|rect| screen.contains_rect(*rect));
            }
            assert_eq!(seen, [true; 6], "{window:?}");
        }
    }

    #[test]
    fn nothing_moves_where_it_must_not() {
        type Change = (&'static str, bool, fn(&mut TestApp));
        let states: [Change; 12] = [
            ("an own playlist", true, |_| {}),
            ("a filter of blanks", true, |test| test.app.list_filter = "  ".into()),
            ("a filter", false, |test| test.app.list_filter = "song".into()),
            ("a sorting", false, |test| test.app.list_order = ListSort::Title.into()),
            ("a selection", false, |test| test.app.selects_all = true),
            ("no connection", false, |test| test.app.offline = true),
            ("an album", false, |test| test.app.open_playlist.as_mut().unwrap().uuid = "album:22".into()),
            ("a playlist of someone else", false, |test| test.app.open_playlist.as_mut().unwrap().uuid = "someone".into()),
            ("a mix", false, |test| test.app.open_playlist.as_mut().unwrap().uuid = "mix:1".into()),
            ("the liked songs", false, |test| test.app.open_playlist.as_mut().unwrap().uuid = LIKED_UUID.into()),
            ("an old cache", false, |test| test.songs().iter_mut().for_each(|song| song.item_id = None)),
            ("one song", false, |test| test.songs().truncate(1)),
        ];
        for (what, can_move, change) in states {
            for theme in THEMES {
                let (mut test, _) = with_in(theme, &[1, 2, 3, 4]);
                change(&mut test);
                settled(&mut test);
                assert_eq!(handle(&mut test, 1).is_some(), can_move, "{theme}, {what}");
                let start = title(&mut test, 1);
                let drawn = drag(&mut test, start, start + vec2(0.0, 130.0));
                assert_eq!(!lines(&drawn).is_empty(), can_move, "{theme}, {what}");
                if can_move {
                    test.frame(vec![escape()]);
                }
                drops(&mut test, start + vec2(0.0, 130.0));
                settled(&mut test);
                let drawn = menu(&mut test, 1);
                assert!(drawn.contains("Add to queue"), "{theme}, {what}");
                assert_eq!(drawn.contains(END), can_move, "{theme}, {what}");
                assert!(changes(&mut test).is_empty() && page_ids(&test)[0] == 1);
            }
        }
    }

    #[test]
    fn a_row_without_an_id_is_left_alone() {
        let (mut test, _) = with(&[1, 2, 3, 4]);
        test.songs()[1].item_id = None;
        settled(&mut test);
        assert!(handle(&mut test, 2).is_none() && handle(&mut test, 3).is_some());
        // TIDAL could not be told which one it goes before
        drags_to(&mut test, 4, 2, -15.0);
        assert!(changes(&mut test).is_empty());
        assert_eq!(page_ids(&test), [1, 2, 3, 4]);
    }

    #[test]
    fn the_handle_has_its_own_room() {
        for theme in THEMES {
            let (mut test, _) = with_in(theme, &[1, 2, 3, 4]);
            test.songs()[1].title = "A long title ".repeat(30);
            // the artist ends beside the handle in Flood, the album in Glass
            let mut long_song = song(2);
            (long_song.item_id, long_song.title) = (test.songs()[1].item_id.clone(), test.songs()[1].title.clone());
            long_song.artist.as_mut().unwrap().name = "Long name ".repeat(30);
            long_song.album.as_mut().unwrap().title = "Long name ".repeat(30);
            test.songs()[1] = long_song;
            let long = |test: &mut TestApp| settled(test).containing("A long title")[0];
            test.frame(vec![Event::PointerMoved(Pos2::ZERO)]);
            let before = long(&mut test);
            assert!(!test.frame(vec![]).contains(icons::DOTS_SIX_VERTICAL), "{theme}");
            test.frame(vec![Event::PointerMoved(before.center())]);
            assert_eq!(long(&mut test), before, "{theme}: no text moves under the mouse");
            let drawn = test.frame(vec![]);
            let [handle, heart] = [icons::DOTS_SIX_VERTICAL, icons::HEART].map(|icon| {
                let icons = drawn.texts(icon);
                *icons.iter().find(|rect| (rect.center().y - before.center().y).abs() < 20.0).unwrap_or_else(|| panic!("{theme}: no {icon}"))
            });
            let names = drawn.containing("Long name");
            assert!(names.iter().any(|rect| rect.right() > handle.left() - 60.0), "{theme}: {names:?}");
            assert!(names.iter().chain([&before]).all(|rect| rect.right() <= handle.left()), "{theme}: {names:?} {handle:?}");
            assert!(handle.right() < heart.left(), "{theme}: {before:?} {handle:?} {heart:?}");
            // a click on it plays nothing, a right click opens the menu of the row
            let queue = test.app.queue.len();
            test.click(handle.center());
            assert_eq!((test.app.queue.len(), page_ids(&test)), (queue, vec![1, 2, 3, 4]), "{theme}");
            let end = pos2(handle.center().x, title(&mut test, 4).y + 40.0);
            drag(&mut test, handle.center(), end);
            drops(&mut test, end);
            assert_eq!(page_ids(&test), [1, 3, 4, 2], "{theme}");
            let at = title(&mut test, 3);
            test.frame(vec![Event::PointerMoved(at)]);
            test.press(pos2(handle.center().x, at.y), PointerButton::Secondary);
            assert!(settled(&mut test).contains(TOP), "{theme}");
        }
    }

    #[test]
    fn a_finger_scrolls_and_the_handle_drags() {
        for theme in THEMES {
            let ids: Vec<u64> = (1..=60).collect();
            let (mut test, _) = with_in(theme, &ids);
            let touch = |phase, pos| Event::Touch { device_id: TouchDeviceId(0), id: TouchId(0), phase, pos, force: None };
            let goes = |test: &mut TestApp, from: Pos2, to: Pos2| {
                test.frame(vec![touch(TouchPhase::Start, from), Event::PointerMoved(from), button(from, true)]);
                let moves = (1..=8).map(|step| from.lerp(to, step as f32 / 8.0));
                let drawn = moves.map(|pos| test.frame(vec![touch(TouchPhase::Move, pos), Event::PointerMoved(pos)])).last().unwrap();
                test.frame(vec![touch(TouchPhase::End, to), button(to, false), Event::PointerGone]);
                drawn
            };
            let (start, end) = (title(&mut test, 6), title(&mut test, 3));
            let drawn = goes(&mut test, start, end);
            assert!(lines(&drawn).is_empty(), "{theme}");
            for _ in 0..80 {
                test.frame(vec![]);
            }
            assert!(title(&mut test, 6).y < start.y - 60.0, "{theme}: the finger takes the page along");
            assert_eq!(page_ids(&test), ids, "{theme}");
            let handles = test.frame(vec![]).texts(icons::DOTS_SIX_VERTICAL);
            assert!(handles.len() > 5, "{theme}: a finger has no place before it touches");
            let (from, to) = (handles[2].center(), handles[5].center() + vec2(0.0, 10.0));
            assert_eq!(lines(&goes(&mut test, from, to)).len(), 1, "{theme}");
            assert_ne!(page_ids(&test), ids, "{theme}");
            assert_eq!(changes(&mut test).len(), 1, "{theme}");
            let rests = settled(&mut test).texts("Song 12");
            assert_eq!(settled(&mut test).texts("Song 12"), rests, "{theme}: nothing glides on");
        }
    }

    #[test]
    fn the_page_scrolls_at_its_edges() {
        for theme in THEMES {
            let ids: Vec<u64> = (1..=100).collect();
            let (mut test, _) = with_in(theme, &ids);
            let start = title(&mut test, 3);
            let middle = title(&mut test, 5);
            drag(&mut test, start, middle);
            let rests = settled(&mut test).texts("Song 5");
            assert_eq!(settled(&mut test).texts("Song 5"), rests, "{theme}: in the middle nothing scrolls");

            let bottom = pos2(start.x, WINDOW.y - 1.0);
            test.frame(vec![Event::PointerMoved(bottom)]);
            for _ in 0..900 {
                test.frame(vec![]);
            }
            assert!(test.frame(vec![]).contains("Song 100"), "{theme}");
            drops(&mut test, bottom);
            assert_eq!(page_ids(&test).last(), Some(&3), "{theme}");

            let last = title(&mut test, 3);
            let top = pos2(start.x, 0.0);
            drag(&mut test, last, top);
            for _ in 0..900 {
                test.frame(vec![]);
            }
            drops(&mut test, top);
            assert_eq!(page_ids(&test)[..3], [3, 1, 2], "{theme}");
            assert_eq!(changes(&mut test).len(), 2);
        }
    }

    fn own(old: u64, new: u64) -> Own {
        let voice = Voice { volume: Curve::flat(1.0), bass: Curve::flat(1.0), filter: Curve::flat(0.0) };
        let mix = Mix { kind: Kind::Fade, leave: 180.0, length: 8.0, takeover: 0.5, old: voice, new: voice, repeat: None, enter: 4.0, tempo: Tempo::SAME };
        Own { list: "Morning".into(), old, new, old_seconds: 200.0, new_seconds: 200.0, bars: 4, has_own_curves: false, mix }
    }

    #[test]
    fn transitions_stay_with_their_songs() {
        let (mut test, mut there) = with(&[1, 2, 3, 4, 5]);
        test.app.cfg.set_mixes("Morning", true);
        test.app.mixing.mixes().put(own(2, 3));
        test.frame(vec![Event::PointerMoved(Pos2::ZERO)]);
        settled(&mut test);
        let is_there = |test: &mut TestApp| {
            test.frame(vec![Event::PointerMoved(Pos2::ZERO)]);
            settled(test);
            test.ctx.read_response(Id::new(("transition", 2_u64, 3_u64, 1_usize))).is_some()
        };
        assert!(is_there(&mut test));
        drags_to(&mut test, 3, 5, 15.0);
        assert_eq!(page_ids(&test), [1, 2, 4, 5, 3]);
        answer(&mut test, &mut there);
        arrives(&mut test, there.tracks());
        assert!(!is_there(&mut test), "they are apart");
        drags_to(&mut test, 3, 4, -15.0);
        assert_eq!(page_ids(&test), [1, 2, 3, 4, 5]);
        assert!(is_there(&mut test));
        let own_one = test.app.mixing.notes(&test.app.list_key("Morning")).own.contains_key(&(2, 3));
        assert!(own_one);
    }

    #[test]
    fn no_transition_is_offered_during_a_drag() {
        let (mut test, _) = with(&[1, 2, 3, 4, 5]);
        test.app.cfg.set_mixes("Morning", true);
        test.app.mixing.mixes().put(own(2, 3));
        settled(&mut test);
        let is_there = |test: &TestApp| (1_u64..5).any(|id| test.ctx.read_response(Id::new(("transition", id, id + 1, 1_usize))).is_some());
        assert!(is_there(&test));
        let (start, end) = (title(&mut test, 1), title(&mut test, 4));
        drag(&mut test, start, end);
        test.frame(vec![]);
        assert!(!is_there(&test));
        drops(&mut test, end);

        // a press on such a button lifts no song
        let (mut test, _) = with(&[1, 2, 3, 4, 5]);
        test.app.cfg.set_mixes("Morning", true);
        test.app.mixing.mixes().put(own(2, 3));
        settled(&mut test);
        let at = test.ctx.read_response(Id::new(("transition", 2_u64, 3_u64, 1_usize))).unwrap().rect.center() + vec2(0.0, 9.0);
        let drawn = drag(&mut test, at, at + vec2(0.0, 130.0));
        assert!(lines(&drawn).is_empty());
    }

    #[test]
    fn a_drag_at_rest_draws_nothing_anew() {
        let (mut test, _) = with(&(1..=100).collect::<Vec<_>>());
        test.app.playing = false;
        (0..6).for_each(|_| drop(settled(&mut test)));
        let calm = settled(&mut test).repaint;
        assert!(!calm.is_zero());
        let (start, middle) = (title(&mut test, 3), title(&mut test, 5));
        drag(&mut test, start, middle);
        settled(&mut test);
        assert_eq!(settled(&mut test).repaint, calm);
        test.frame(vec![Event::PointerMoved(pos2(start.x, WINDOW.y - 1.0))]);
        assert!(test.frame(vec![]).repaint.is_zero(), "while the page scrolls");
        test.frame(vec![Event::PointerMoved(pos2(start.x, 0.0))]);
        for _ in 0..300 {
            test.frame(vec![]);
        }
        assert_eq!(settled(&mut test).repaint, calm, "at its end there is nothing to scroll");
    }

    #[test]
    fn a_move_that_tidal_refuses_is_taken_back() {
        let (mut test, mut there) = with(&[1, 2, 3, 4]);
        drags_to(&mut test, 4, 1, -15.0);
        assert_eq!(page_ids(&test), [4, 1, 2, 3]);
        changes(&mut test);
        // the song has gone on another device
        there.list.remove(3);
        tell(&mut test, Ev::Error("The song is no longer in “Morning”".into()));
        arrives(&mut test, there.tracks());
        assert_eq!(page(&test), there.list);
        assert!(!test.app.undo_playlist());
        settled(&mut test);
        drags_to(&mut test, 3, 1, -15.0);
        answer(&mut test, &mut there);
        assert_eq!((page_ids(&test), page(&test)), (vec![3, 1, 2], there.list.clone()));
    }

    #[test]
    fn the_page_does_not_follow_a_song_whose_move_is_refused() {
        for theme in THEMES {
            for is_undo in [false, true] {
                let ids: Vec<u64> = (1..=100).collect();
                let (mut test, mut there) = with_in(theme, &ids);
                let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -1500.0), modifiers: Modifiers::NONE };
                test.frame(vec![Event::PointerMoved((test.window / 2.0).to_pos2()), wheel]);
                (0..5).for_each(|_| drop(settled(&mut test)));
                let places = |test: &mut TestApp| {
                    let drawn = settled(test);
                    ids.iter().filter_map(|id| Some((*id, drawn.texts(&format!("Song {id}")).first()?.center()))).filter(|(_, at)| at.y < 780.0).collect::<Vec<_>>()
                };
                let top = test.app.refresh.seen.as_ref().expect("a page that is scrolled").row;
                assert!(top > 10, "{theme}: {top}");
                if is_undo {
                    test.app.move_in_playlist(top, 2);
                    answer(&mut test, &mut there);
                    assert_eq!(message(&test), "Moved in “Morning”");
                }
                let before = places(&mut test);
                if is_undo {
                    presses_undo(&mut test);
                } else {
                    test.app.move_in_playlist(2, top);
                }
                settled(&mut test);
                assert_ne!(page(&test), there.list, "{theme}, undo: {is_undo}");
                changes(&mut test);
                tell(&mut test, Ev::Error("The playlist was changed elsewhere".into()));
                arrives(&mut test, there.tracks());
                assert_eq!(places(&mut test), before, "{theme}, undo: {is_undo}");
            }
        }
    }

    #[test]
    fn a_menu_opens_at_its_top_again() {
        for theme in THEMES {
            let (mut test, _) = with_in(theme, &(1..=30).collect::<Vec<_>>());
            test.window = vec2(760.0, 440.0);
            settled(&mut test);
            let wheel = |down: f32| Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -down), modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved((test.window / 2.0).to_pos2()), wheel(700.0)]);
            (0..5).for_each(|_| drop(settled(&mut test)));
            let shown = test.frame(vec![]);
            let at = (3..30).find_map(|id| shown.texts(&format!("Artist {id}")).first().copied()).expect("a row").center() + vec2(60.0, 0.0);
            let mut top = None;
            for _ in 0..2 {
                test.press(at, PointerButton::Secondary);
                let first = settled(&mut test).containing("Play next")[0];
                assert_eq!(*top.get_or_insert(first), first, "{theme}");
                test.frame(vec![Event::PointerMoved(first.center()), wheel(400.0)]);
                (0..5).for_each(|_| drop(settled(&mut test)));
                let scrolled = test.frame(vec![]).containing("Play next").first().copied();
                assert_ne!(scrolled, Some(first), "{theme}: it scrolls");
                test.frame(vec![escape()]);
                assert!(!settled(&mut test).contains("Play next"), "{theme}: it is closed");
            }
        }
    }

    #[test]
    fn what_cannot_be_sent_does_not_move() {
        let (mut test, _) = with(&[1, 2, 3, 4]);
        while test.app.net.send(Cmd::CheckPlaylists) {}
        drags_to(&mut test, 4, 1, -15.0);
        assert_eq!((page_ids(&test), message(&test)), (vec![1, 2, 3, 4], "Too much is going on, try again in a moment"));
        // the menu was opened before the connection went
        let (mut test, _) = with(&[1, 2, 3, 4]);
        test.app.offline = true;
        test.app.move_in_playlist(0, 3);
        assert_eq!((page_ids(&test), message(&test)), (vec![1, 2, 3, 4], "You're offline: playlists can't be changed now"));
        assert!(changes(&mut test).is_empty());
    }

    #[test]
    fn five_thousand_songs_are_dragged_as_easily() {
        let (mut test, _) = with(&(1..=5000).collect::<Vec<_>>());
        let of_a_frame = |test: &mut TestApp| {
            settled(test);
            let before = allocations();
            let start = std::time::Instant::now();
            test.frame(vec![]);
            (allocations() - before, start.elapsed())
        };
        let (at_rest, time) = of_a_frame(&mut test);
        let (start, end) = (title(&mut test, 2), title(&mut test, 5));
        drag(&mut test, start, end);
        let (dragging, time_dragging) = of_a_frame(&mut test);
        assert_eq!(lines(&test.frame(vec![])).len(), 1);
        let began = std::time::Instant::now();
        drops(&mut test, end);
        let drop = began.elapsed();
        println!("{at_rest} allocations and {time:?}, dragging {dragging} and {time_dragging:?}, the drop {drop:?}");
        assert!(dragging * 10 <= at_rest * 11, "{at_rest}, dragging {dragging}");
        assert!(drop.as_secs_f32() < 0.5, "{drop:?}");
        assert_eq!(changes(&mut test).len(), 1);
    }

    #[test]
    fn a_song_dragged_past_the_edge_lands_at_the_line() {
        let ids: Vec<u64> = (1..=100).collect();
        let (mut test, _) = with(&ids);
        let start = title(&mut test, 2);
        let bottom = pos2(start.x, WINDOW.y - 1.0);
        drag(&mut test, start, bottom);
        for _ in 0..100 {
            test.frame(vec![]);
        }
        test.frame(vec![Event::PointerMoved(pos2(start.x, 450.0))]);
        test.frame(vec![]);
        let drawn = test.frame(vec![]);
        let line = lines(&drawn)[0].center().y;
        let below = (3..=100).find(|id| drawn.texts(&format!("Song {id}")).first().is_some_and(|rect| rect.center().y > line)).unwrap();
        drops(&mut test, pos2(start.x, 450.0));
        let page = page_ids(&test);
        let place = page.iter().position(|id| *id == 2).unwrap();
        assert_eq!(page[place + 1], below);
        assert_eq!(song(2).id, 2);
    }
}
