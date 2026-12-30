//! What the rows of a mixed list have besides the song: its tempo and key, and the button for the transition to the
//! next one.

use eframe::egui::{pos2, vec2, FontId, Id, Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType};
use egui_phosphor::regular as icons;

use super::mixing::ListNotes;
use crate::model::Track;
use crate::theme::look;
use crate::theme::parts::Rows;
use crate::transition::edit::{camelot, key_name};
use crate::transition::key_of;
use crate::ui;

/// Between the artist and the numbers.
const GAP: f32 = 10.0;

#[derive(Clone, Copy)]
pub(super) struct Row<'a> {
    pub song: &'a Track,
    /// Which of the rows with this song it is.
    pub nth: usize,
    pub rect: Rect,
}

fn button_id(old: u64, new: u64, nth: usize) -> Id {
    Id::new(("transition", old, new, nth))
}

/// What has the keyboard, if it is in this layer.
pub(super) fn focused(ui: &Ui) -> Option<Rect> {
    let id = ui.memory(|memory| memory.focused())?;
    ui.ctx().read_response(id).filter(|resp| resp.layer_id == ui.layer_id()).map(|resp| resp.rect)
}

/// Comes after both rows, so that it lies on top of them. Without a transition of the user's own it is there only
/// while one of the two is pointed at or has the keyboard. `own`: whether the one of the user is played. Answers whether
/// it was clicked.
pub(super) fn transition_button(ui: &Ui, rows: Rows, upper: &Row, lower: &Row, own: Option<bool>, focused: Option<Rect>) -> bool {
    let from_left = match rows {
        Rows::Text => 24.0,
        Rows::Covers => 18.0,
    };
    let center = pos2(upper.rect.left() + from_left, (upper.rect.bottom() + lower.rect.top()) / 2.0);
    let place = Rect::from_center_size(center, vec2(28.0, 24.0));
    if !ui.is_rect_visible(place) {
        return false;
    }
    let both = upper.rect.union(lower.rect);
    if own.is_none() && !ui::is_pointed_at(ui, both) && !focused.is_some_and(|rect| both.contains(rect.center())) {
        return false;
    }
    let l = look();
    let resp = ui.interact(place, button_id(upper.song.id, lower.song.id, upper.nth), Sense::click());
    ui::pointer_on_hover(&resp);
    let disc = Rect::from_center_size(center, vec2(18.0, 18.0));
    let painter = ui.painter();
    let (fill, ink, edge) = match (own == Some(true), resp.hovered()) {
        (true, _) => (l.accent, l.on_accent, l.accent),
        (false, true) => (l.text, l.background, l.text),
        (false, false) => (l.background, l.text, l.text),
    };
    painter.rect(disc, l.pill(18.0), fill, Stroke::new(1.0_f32, edge), StrokeKind::Inside);
    ui::paint_icon(painter, center, icons::INTERSECT, 14.0, ink, ui::fill_family());
    ui::focus_ring(ui, &resp, l.pill(24.0));
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("Transition from {} to {}", upper.song.title, lower.song.title)));
    let hint = match own {
        Some(true) => "Your own transition between these two songs",
        Some(false) => "Your own transition is not used: one of these songs has another length now",
        None => "Change the transition between these two songs",
    };
    resp.on_hover_text(hint).clicked()
}

/// "111 · 6B" for a song of 111 beats a minute in B flat major, right of its artist, who ends at `left`. Without
/// room up to `right` there is nothing.
pub(super) fn paint_numbers(ui: &Ui, id: Id, notes: &ListNotes, song: &Track, [left, right]: [f32; 2], middle: f32, size: f32) {
    let told = song.bpm.map(f64::from).filter(|bpm| *bpm > 0.0);
    let bpm = notes.tempos.get(&song.id).copied().or(told).map(|bpm| format!("{bpm:.0}"));
    let key = key_of(song.key.as_deref(), song.key_scale.as_deref());
    let (text, hint) = match (bpm, key) {
        (Some(bpm), Some(key)) => (format!("{bpm} · {}", camelot(key)), format!("{bpm} beats a minute, {}", key_name(key))),
        (Some(bpm), None) => (bpm.clone(), format!("{bpm} beats a minute")),
        (None, Some(key)) => (camelot(key), key_name(key)),
        (None, None) => return,
    };
    let galley = ui.painter().layout_no_wrap(text, FontId::proportional(size), look().text_dim);
    let place = Rect::from_min_size(pos2(left + GAP, middle - galley.size().y / 2.0), galley.size());
    if place.right() > right {
        return;
    }
    ui.painter().galley(place.min, galley, look().text_dim);
    ui.interact(place, id, Sense::hover()).on_hover_text(hint);
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2};

    use super::*;
    use crate::app::test_app::{allocations, song, Drawn, TestApp};
    use crate::app::ListSort;
    use crate::beat::{Grid, Shape};
    use crate::model::Playlist;
    use crate::net::Cmd;
    use crate::theme::files::{FLOOD, GLASS};
    use crate::transition::own::Own;
    use crate::transition::{Curve, Kind, Mix, Tempo, TransitionMode, Voice};

    /// "Morning" with `count` songs is open and mixed.
    fn list(count: u64) -> TestApp {
        list_in(GLASS, count)
    }

    fn list_in(theme: &str, count: u64) -> TestApp {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.cfg.theme = theme.into();
        test.app.cfg.set_mixes("Morning", true);
        test.open_songs(count);
        test.wait_for_fonts();
        (0..3).for_each(|_| drop(test.frame(vec![])));
        test
    }

    fn own(old: u64, new: u64) -> Own {
        let voice = Voice { volume: Curve::flat(1.0), bass: Curve::flat(1.0), filter: Curve::flat(0.0) };
        let mix = Mix { kind: Kind::Fade, leave: 180.0, length: 8.0, takeover: 0.5, old: voice, new: voice, repeat: None, enter: 4.0, tempo: Tempo::SAME };
        Own { list: "Morning".into(), old, new, old_seconds: 200.0, new_seconds: 200.0, bars: 4, has_own_curves: false, mix }
    }

    fn title(drawn: &Drawn, id: u64) -> Rect {
        *drawn.texts(&format!("Song {id}")).first().unwrap_or_else(|| panic!("song {id} is not in view"))
    }

    fn point_at(test: &mut TestApp, pos: Pos2) -> Drawn {
        test.frame(vec![Event::PointerMoved(pos)]);
        test.frame(vec![])
    }

    fn point_at_song(test: &mut TestApp, id: u64) -> Drawn {
        let place = title(&test.frame(vec![]), id).center();
        point_at(test, place)
    }

    /// Between the first rows with these songs.
    fn button(test: &TestApp, old: u64, new: u64) -> Option<Rect> {
        test.ctx.read_response(button_id(old, new, 1)).map(|resp| resp.rect)
    }

    fn edited(test: &TestApp) -> Option<(u64, u64)> {
        test.app.mix_editor.as_ref().map(|editor| (editor.old.id, editor.new.id))
    }

    fn scroll(test: &mut TestApp, up: f32) -> Drawn {
        // beside a menu that is open there
        let place = title(&test.frame(vec![]), 3).center() + vec2(320.0, 0.0);
        point_at(test, place);
        test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, up), modifiers: Modifiers::NONE }]);
        (0..40).for_each(|_| drop(test.frame(vec![])));
        test.frame(vec![])
    }

    #[test]
    fn a_pointed_row_shows_the_buttons_beside_it() {
        for theme in [GLASS, FLOOD] {
            let mut test = list_in(theme, 12);
            let nowhere = point_at(&mut test, Pos2::ZERO);
            let [upper, lower] = [2, 3].map(|id| title(&nowhere, id));
            assert!((1..5).all(|id| button(&test, id, id + 1).is_none()), "{theme}");
            point_at_song(&mut test, 2);
            assert!(button(&test, 1, 2).is_some() && button(&test, 3, 4).is_none(), "{theme}");
            let place = button(&test, 2, 3).expect("a button");
            assert!(place.center().y > upper.center().y && place.center().y < lower.center().y && place.right() < upper.left(), "{theme}: {place:?}");
            assert_eq!(place.size(), vec2(28.0, 24.0), "{theme}");
            // on the button itself, and then beside the rows
            point_at(&mut test, place.center());
            assert!(button(&test, 2, 3).is_some(), "{theme}");
            point_at(&mut test, Pos2::ZERO);
            assert!(button(&test, 2, 3).is_none(), "{theme}");
        }
    }

    #[test]
    fn a_transition_of_ones_own_is_always_marked() {
        let mut test = list(12);
        test.app.mixing.mixes().put(own(3, 4));
        point_at(&mut test, Pos2::ZERO);
        assert!(button(&test, 3, 4).is_some());
        assert!(button(&test, 2, 3).is_none() && button(&test, 4, 5).is_none());
        // the two are no longer in a row
        test.app.list_order = ListSort::Title.into();
        test.app.list_filter = "Song 1".into();
        test.frame(vec![]);
        test.frame(vec![]);
        assert!(button(&test, 3, 4).is_none());
    }

    #[test]
    fn a_transition_that_is_not_used_does_not_promise_one() {
        let hint = |test: &mut TestApp| {
            let place = button(test, 3, 4).expect("a button").center();
            (0..20).for_each(|_| drop(point_at(test, place)));
            let drawn = test.frame(vec![]);
            let hints = ["Your own transition between these two songs", "Your own transition is not used: one of these songs has another length now"];
            let fill = drawn.shapes.iter().rev().find_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if rect.rect.size() == vec2(18.0, 18.0) && rect.rect.center().distance(place) < 1.0 => Some(rect.fill),
                _ => None,
            });
            (hints.map(|hint| drawn.contains(hint)), fill == Some(look().accent))
        };
        let shape = |seconds: f64| Some(Shape { seconds, sound_from: 0.0, loud_from: 0.0, loud_to: 150.0, grid: None });
        let mut test = list(12);
        test.app.mixing.mixes().put(own(3, 4));
        point_at(&mut test, Pos2::ZERO);
        assert_eq!(hint(&mut test), ([true, false], true));
        test.app.mixing.shape_arrived(4, shape(200.9));
        assert_eq!(hint(&mut test), ([true, false], true));
        test.app.mixing.shape_arrived(4, shape(203.0));
        assert_eq!(hint(&mut test), ([false, true], false));
        // it is still marked, so that it can be found
        point_at(&mut test, Pos2::ZERO);
        assert!(button(&test, 3, 4).is_some());

        // before it was measured, what TIDAL tells counts
        let mut test = list(12);
        test.app.mixing.mixes().put(own(3, 4));
        test.songs()[2].duration = 170;
        point_at(&mut test, Pos2::ZERO);
        assert_eq!(hint(&mut test), ([false, true], false));
    }

    #[test]
    fn only_ones_own_mixed_lists_have_buttons() {
        type Case = (&'static str, fn(&mut TestApp), bool);
        let cases: [Case; 8] = [
            ("one's own", |_| (), true),
            ("everything is mixed", |test| {
                test.app.cfg.set_mixes("Morning", false);
                test.app.cfg.set_transition(TransitionMode::Mix);
            }, true),
            ("the liked songs", |test| {
                test.app.cfg.set_mixes("liked", true);
                test.app.open_playlist.as_mut().unwrap().uuid = "liked".into();
            }, true),
            ("Mix is off", |test| test.app.cfg.set_mixes("Morning", false), false),
            ("somebody else's", |test| test.app.playlists.retain(|list| list.uuid != "Morning"), false),
            ("a mix of TIDAL", |test| {
                test.app.cfg.set_mixes("mix:1", true);
                test.app.open_playlist.as_mut().unwrap().uuid = "mix:1".into();
            }, false),
            ("an album", |test| {
                test.app.cfg.set_transition(TransitionMode::Mix);
                test.app.open_playlist.as_mut().unwrap().uuid = "album:1".into();
            }, false),
            ("a jam", |test| test.app.join_silent_jam(), false),
        ];
        for (what, change, expected) in cases {
            let mut test = list(12);
            change(&mut test);
            test.app.mixing.mixes().put(own(3, 4));
            test.frame(vec![]);
            let pos = title(&test.frame(vec![]), 3).center();
            point_at(&mut test, pos);
            assert_eq!(button(&test, 2, 3).is_some(), expected, "{what}");
            assert_eq!(button(&test, 3, 4).is_some(), expected, "{what}, with an entry");
            // the menu says the same
            test.press(pos, PointerButton::Secondary);
            assert_eq!(test.frame(vec![]).contains("Transition to the next song"), expected, "{what}");
        }

        let mut test = list(12);
        test.songs()[3] = song(3);
        test.frame(vec![]);
        point_at_song(&mut test, 3);
        assert!(button(&test, 2, 3).is_some() && button(&test, 3, 3).is_none(), "the same song twice");
    }

    #[test]
    fn a_pair_that_is_there_twice_has_two_buttons() {
        let mut test = list(12);
        test.songs()[4..6].clone_from_slice(&[song(1), song(2)]);
        test.app.mixing.mixes().put(own(1, 2));
        point_at(&mut test, Pos2::ZERO);
        let drawn = test.frame(vec![]);
        for (index, nth) in [(0, 1), (1, 2)] {
            let place = test.ctx.read_response(button_id(1, 2, nth)).expect("a button").rect.center();
            let [upper, lower] = [1, 2].map(|id| drawn.texts(&format!("Song {id}"))[index].center());
            assert!(place.y > upper.y && place.y < lower.y, "{nth}: {place:?} between {upper:?} and {lower:?}");
        }
    }

    #[test]
    fn a_click_enter_and_the_menu_open_the_editor() {
        for theme in [GLASS, FLOOD] {
            let mut test = list_in(theme, 12);
            point_at_song(&mut test, 2);
            let place = button(&test, 2, 3).unwrap();
            let playing = test.app.queue.len();
            // also at the edge, where the row lies under it
            test.click(place.center_top() + vec2(0.0, 2.0));
            assert_eq!(edited(&test), Some((2, 3)), "{theme}");
            assert_eq!(test.app.queue.len(), playing, "{theme}: the row was not clicked");
        }

        let mut test = list(12);
        point_at_song(&mut test, 4);
        test.ctx.memory_mut(|memory| memory.request_focus(button_id(4, 5, 1)));
        point_at(&mut test, Pos2::ZERO);
        assert!(button(&test, 4, 5).is_some(), "it stays while it has the focus");
        test.frame(vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        test.frame(vec![]);
        assert_eq!(edited(&test), Some((4, 5)));

        let mut test = list(12);
        let place = title(&test.frame(vec![]), 5).center();
        test.press(place, PointerButton::Secondary);
        let entry = test.frame(vec![]).containing("Transition to the next song")[0];
        test.click(entry.center());
        assert_eq!(edited(&test), Some((5, 6)));

        let mut test = list(6);
        let place = title(&test.frame(vec![]), 6).center();
        test.press(place, PointerButton::Secondary);
        assert!(!test.frame(vec![]).contains("Transition to the next song"), "nothing comes after the last one");
    }

    #[test]
    fn a_row_with_the_focus_shows_its_buttons() {
        let mut test = list(12);
        point_at(&mut test, Pos2::ZERO);
        let tab = |test: &mut TestApp| {
            test.frame(vec![Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
            test.frame(vec![]);
        };
        let reached = (0..300).any(|_| {
            tab(&mut test);
            test.ctx.memory(|memory| memory.focused()) == Some(button_id(1, 2, 1))
        });
        assert!(reached, "Tab gets to the button");
    }

    #[test]
    fn in_a_filtered_list_the_shown_rows_count() {
        let mut test = list(40);
        test.app.list_filter = "Song 1".into();
        test.frame(vec![]);
        let drawn = test.frame(vec![]);
        // 1, 10, 11, …
        let between = title(&drawn, 10).center();
        point_at(&mut test, between);
        let place = button(&test, 1, 10).expect("a button");
        test.click(place.center());
        assert_eq!(edited(&test), Some((1, 10)));
    }

    #[test]
    fn no_row_moves_for_a_button() {
        for theme in [GLASS, FLOOD] {
            let rows = |is_own: bool| {
                let mut test = list_in(theme, 40);
                if is_own {
                    (1..40).for_each(|id| assert!(test.app.mixing.mixes().put(own(id, id + 1))));
                } else {
                    // the same page, and none of the user's own
                    test.app.playlists.iter_mut().for_each(|list| *list = Playlist { uuid: format!("not {}", list.uuid), ..list.clone() });
                }
                let places = |drawn: &Drawn| -> Vec<(u64, Vec<Rect>)> { (1..=40).map(|id| (id, [format!("Song {id}"), format!("Artist {id}")].iter().flat_map(|text| drawn.texts(text)).collect())).collect() };
                let top = places(&point_at(&mut test, Pos2::ZERO));
                assert_eq!(button(&test, 1, 2).is_some(), is_own);
                let further = scroll(&mut test, -54.0 * 22.0);
                (top, places(&further))
            };
            let (with, without) = (rows(true), rows(false));
            let seen: Vec<u64> = with.1.iter().filter(|(_, places)| !places.is_empty()).map(|(id, _)| *id).collect();
            assert!(seen.contains(&25), "{theme}: {seen:?}");
            assert_eq!(with, without, "{theme}");
        }
    }

    #[test]
    fn an_open_menu_stays_on_its_song_while_the_list_scrolls() {
        let mut test = list(40);
        (1..40).for_each(|id| assert!(test.app.mixing.mixes().put(own(id, id + 1))));
        let place = title(&test.frame(vec![]), 5).center();
        test.press(place, PointerButton::Secondary);
        assert!(test.frame(vec![]).contains("Transition to the next song"));
        scroll(&mut test, -54.0 * 12.0);
        let drawn = test.frame(vec![]);
        assert!(drawn.texts("Song 5").is_empty(), "its row is out of view");
        let entry = drawn.containing("Transition to the next song");
        assert_eq!(entry.len(), 1);
        test.click(entry[0].center());
        assert_eq!(edited(&test), Some((5, 6)));
    }

    fn with_numbers(id: u64, bpm: Option<f32>, key: Option<&str>) -> Track {
        Track { bpm, key: key.map(str::to_owned), key_scale: key.map(|_| "MAJOR".to_owned()), ..song(id) }
    }

    #[test]
    fn tempo_and_key_stand_beside_the_artist() {
        for theme in [GLASS, FLOOD] {
            let mut test = list_in(theme, 6);
            test.songs()[..4].clone_from_slice(&[with_numbers(1, Some(111.4), Some("Bb")), with_numbers(2, Some(90.0), None), with_numbers(3, None, Some("F")), song(4)]);
            test.app.mixing.shape_arrived(2, Some(Shape { seconds: 200.0, sound_from: 0.0, loud_from: 0.0, loud_to: 190.0, grid: Some(Grid { beat: 0.5, first: 0.0, head: 3.0, tail: 3.0 }) }));
            test.frame(vec![]);
            let drawn = test.frame(vec![]);
            for (id, text) in [(1, "111 · 6B"), (2, "120"), (3, "7B")] {
                let place = *drawn.texts(text).first().unwrap_or_else(|| panic!("{theme}: no {text:?}"));
                let artist = drawn.texts(&format!("Artist {id}"))[0];
                assert!(place.left() >= artist.right() && (place.center().y - artist.center().y).abs() < 2.0, "{theme}: {place:?} beside {artist:?}");
            }
            assert!(drawn.containing("90").is_empty(), "{theme}: what was measured counts");
            // the hint
            let place = drawn.texts("111 · 6B")[0].center();
            (0..20).for_each(|_| drop(point_at(&mut test, place)));
            assert!(test.frame(vec![]).contains("111 beats a minute, B flat major"), "{theme}");
            // the row is still what is clicked
            test.click(place);
            assert_eq!(test.app.current.as_ref().map(|song| song.id), Some(1), "{theme}");

            test.app.cfg.set_mixes("Morning", false);
            test.frame(vec![]);
            assert!(!test.frame(vec![]).contains("111 · 6B"), "{theme}: only where the songs are mixed");
        }
    }

    #[test]
    fn a_narrow_row_leaves_the_numbers_out() {
        for theme in [GLASS, FLOOD] {
            let mut test = list_in(theme, 6);
            let long = "An artist with a name that takes more room than any row of a small window can have for it, and then some";
            for track in test.songs() {
                *track = with_numbers(track.id, Some(111.0), Some("Bb"));
                track.artist.as_mut().unwrap().name = long.into();
            }
            test.window = vec2(480.0, 600.0);
            (0..3).for_each(|_| drop(test.frame(vec![])));
            assert!(!test.frame(vec![]).contains("111 · 6B"), "{theme}");
        }
    }

    #[test]
    fn a_long_list_costs_nothing_more() {
        let mut test = list(200);
        (1..200).for_each(|id| assert!(test.app.mixing.mixes().put(own(id, id + 1))));
        while test.commands.try_recv().is_ok() {}
        (0..20).for_each(|_| drop(test.frame(vec![])));
        let asked = std::iter::from_fn(|| test.commands.try_recv().ok()).filter(|cmd| !matches!(cmd, Cmd::Image(_) | Cmd::ResolveTrack { .. } | Cmd::LoadTrackInfo { .. }));
        assert_eq!(asked.count(), 0);

        let of_a_frame = |songs| {
            let mut test = list(songs);
            (0..5).for_each(|_| drop(test.frame(vec![])));
            let before = allocations();
            test.frame(vec![]);
            allocations() - before
        };
        let (few, many) = (of_a_frame(100), of_a_frame(1100));
        assert!(many < few + 100, "{few} allocations with 100 songs, {many} with 1100");
    }

    #[test]
    fn a_page_with_buttons_rests() {
        let mut test = list(12);
        test.app.playing = false;
        test.app.mixing.mixes().put(own(3, 4));
        // a row that is pointed at gets its song ready after a while
        point_at(&mut test, Pos2::ZERO);
        (0..40).for_each(|_| drop(test.frame(vec![])));
        assert!(button(&test, 3, 4).is_some());
        assert!(test.frame(vec![]).repaint >= std::time::Duration::from_millis(400));
    }
}
