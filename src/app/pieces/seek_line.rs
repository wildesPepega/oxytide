//! The song as a line across the window: how far it is, and where a click would go.

use eframe::egui::{self, pos2, Align2, Color32, CursorIcon, FontId, Id, Pos2, Rect, Sense, Ui};

use super::place_of;
use super::player::{time_at, Grab};
use crate::app::App;
use crate::model::format_duration;
use crate::theme::layout::{Cell, Placed, What};
use crate::theme::look;
use crate::theme::parts::{Options, Piece, SeekStyle};
use crate::ui;

pub(super) const ROOM: f32 = 24.0;
const LINE_BELOW_TOP: f32 = 7.0;
const THIN: f32 = 1.0;
const PLAYED: f32 = 2.0;
const HANDLE: f32 = 5.0;
const HELD: f32 = 7.0;
const TICK: f32 = 9.0;
const TIME: f32 = 11.0;
/// The least room between the time and the edges of the window.
const EDGE: f32 = 8.0;
const REST: f32 = 0.35;

/// What the line shows in this frame.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Line {
    /// Where the line is, across the window.
    pub y: f32,
    pub played_to: Option<f32>,
    /// Centre and radius.
    pub handle: Option<(Pos2, f32)>,
    /// The x of the tick, the left edge of its time and the time.
    pub mark: Option<(f32, f32, String)>,
}

/// A line, and what it is painted with once everything beside it is.
pub struct LateLine {
    line: Line,
    painter: egui::Painter,
    color: Color32,
}

fn is_line(piece: &Piece) -> bool {
    piece.options == Options::Seek { style: SeekStyle::Line }
}

pub(super) fn has_line(placed: &[Placed]) -> bool {
    placed.iter().any(|placed| matches!(&placed.cell.what, What::Piece(piece) if is_line(piece)))
}

/// Whether a seek line in `cell` lies at the height of another one of these `cells`.
pub(super) fn crosses_a_neighbour(cell: &Cell, cells: &[Cell], placed: &[Placed]) -> bool {
    fn any_line(cell: &Cell, test: &dyn Fn(&Cell) -> bool) -> bool {
        match &cell.what {
            What::Group(inner, _) => inner.cells.iter().any(|cell| any_line(cell, test)),
            What::Piece(piece) => is_line(piece) && test(cell),
        }
    }
    any_line(cell, &|line| {
        let Some(band) = place_of(placed, line) else { return false };
        let mut others = cells.iter().filter(|other| other.name != cell.name).filter_map(|other| place_of(placed, other));
        // neighbouring rows share an edge
        others.any(|other| other.y_range().shrink(0.1).intersects(band.y_range()))
    })
}

impl App {
    /// `cell` is the whole area. It says how high the line lies, not how long it is.
    pub(super) fn piece_seek_line(&mut self, ui: &mut Ui, name: &str, cell: Rect) {
        let band = Rect::from_x_y_ranges(ui.ctx().screen_rect().x_range(), cell.y_range());
        ui.set_clip_rect(band);
        if self.can_seek() {
            let resp = ui.interact(band, Id::new(("seek line", name)), Sense::CLICK | Sense::DRAG);
            let (is_new, is_escaped) = ui.input(|i| (i.pointer.primary_pressed(), i.key_pressed(egui::Key::Escape)));
            if is_escaped {
                self.seek_drag.take_if(|drag| drag.from.is_none());
            }
            let is_held = is_new || self.seek_drag.as_ref().is_some_and(|drag| drag.area == resp.id);
            if let Some(pointer) = resp.interact_pointer_pos().filter(|_| is_held && resp.clicked()) {
                self.scrub = time_at(pointer.x, band, self.duration);
                self.seek_to_scrub();
            }
            self.drag_seek(ui, &resp, Grab::Here);
            self.song_menu(&resp);
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
        }
        let is_over = |area: Rect| !ui::is_covered(ui) && ui.ctx().rect_contains_pointer(ui.layer_id(), area);
        let is_near = self.scrubbing || is_over(band) || self.seek_area.is_some_and(is_over);
        let line = self.line(ui, band, is_near);
        #[cfg(test)]
        {
            self.seek_line = line.clone();
        }
        self.seek_lines.extend(line.map(|line| LateLine { line, painter: ui.painter().clone(), color: look().text }));
    }

    /// After all cells: their backgrounds would hide a line that still takes the clicks there, and what they do
    /// with the cursor would count in a drag.
    pub(super) fn finish_seek_lines(&mut self, ui: &Ui) {
        let lines = std::mem::take(&mut self.seek_lines);
        if self.scrubbing && !lines.is_empty() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        for line in &lines {
            line.paint();
        }
    }

    /// `None` without a song.
    fn line(&self, ui: &Ui, band: Rect, is_near: bool) -> Option<Line> {
        self.current.as_ref()?;
        let y = band.top() + LINE_BELOW_TOP;
        if !self.can_seek() {
            return Some(Line { y, ..Line::default() });
        }
        let place = || band.left() + (self.shown_position() / self.duration).clamp(0.0, 1.0) as f32 * band.width();
        let played_to = self.front_at(ui.ctx().screen_rect(), y).unwrap_or_else(place);
        let radius = if self.scrubbing { HELD } else { HANDLE };
        let pointer = ui.ctx().pointer_latest_pos().filter(|_| is_near && !self.scrubbing);
        let mark = pointer.map(|pointer| {
            let x = pointer.x.max(band.left()).min(band.right());
            let time = format_duration(time_at(x, band, self.duration));
            let width = ui.fonts(|fonts| fonts.layout_no_wrap(time.clone(), FontId::proportional(TIME), Color32::WHITE).size().x);
            let left = (x - width / 2.0).min(band.right() - EDGE - width).max(band.left() + EDGE);
            (x, left, time)
        });
        Some(Line { y, played_to: Some(played_to), handle: is_near.then_some((pos2(played_to, y), radius)), mark })
    }
}

impl LateLine {
    fn paint(&self) {
        let Self { line, painter, color } = self;
        let band = painter.clip_rect();
        painter.hline(band.x_range(), line.y, (THIN, color.gamma_multiply(REST)));
        if let Some(played_to) = line.played_to {
            painter.hline(band.left()..=played_to, line.y, (PLAYED, *color));
        }
        if let Some((x, left, time)) = &line.mark {
            painter.vline(*x, line.y - TICK / 2.0..=line.y + TICK / 2.0, (THIN, *color));
            painter.text(pos2(*left, band.top() + ROOM), Align2::LEFT_BOTTOM, time, FontId::proportional(TIME), *color);
        }
        if let Some((center, radius)) = line.handle {
            painter.circle_filled(center, radius, *color);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    use eframe::egui::{vec2, Event, Key, Modifiers, PointerButton, Shape, TouchDeviceId, TouchId, TouchPhase};

    use super::super::player::tests::{button, let_go, move_to, press, seeks, watched_flood, TENTH};
    use super::super::shrink::tests::{listed, scroll};
    use super::super::tests::{flood, place, themed, WINDOW};
    use super::*;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::audio::AudioCmd;
    use crate::config::Motion;
    use crate::pulse::BANDS;

    /// Beside the line, where nothing else takes a click.
    const FREE: Pos2 = pos2(700.0, 860.0);
    const SCREEN: Rect = Rect::from_min_max(Pos2::ZERO, pos2(WINDOW.x, WINDOW.y));

    fn frames(test: &mut TestApp, count: usize) -> Drawn {
        for _ in 1..count {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    fn y(test: &TestApp) -> f32 {
        place(test, "seek").top() + 7.0
    }

    /// Flood with a straight front, the song at 50 of its 200 seconds, and what the player is asked.
    fn calm() -> (TestApp, Receiver<AudioCmd>) {
        let (mut test, asked) = watched_flood();
        test.app.cfg.motion = Motion::Calm;
        test.app.position = 50.0;
        frames(&mut test, 30);
        (test, asked)
    }

    fn line(test: &TestApp) -> &Line {
        test.app.seek_line.as_ref().expect("a line")
    }

    fn point(test: &mut TestApp, pointer: Pos2) -> Drawn {
        test.frame(vec![Event::PointerMoved(pointer)]);
        frames(test, 2)
    }

    #[test]
    fn the_row_of_the_line_is_24_high() {
        let test = flood(WINDOW);
        assert_eq!([place(&test, "seek").height(), place(&test, "title").height()], [24.0, 198.0]);
        assert_eq!(place(&test, "content").bottom(), 616.0);
    }

    #[test]
    fn a_click_on_the_line_jumps() {
        let (mut test, asked) = calm();
        let y = y(&test);
        test.click(pos2(720.0, y));
        assert_eq!((seeks(&asked), test.app.now_open, test.app.scrubbing), (vec![100.0], false, false));
    }

    #[test]
    fn the_line_runs_across_the_whole_window() {
        let (mut test, asked) = calm();
        let y = y(&test);
        assert!(place(&test, "foot").left() > 18.0);
        test.click(pos2(18.0, y));
        let sought: Vec<f64> = asked.try_iter().filter_map(|cmd| if let AudioCmd::Seek(to) = cmd { Some(to) } else { None }).collect();
        assert_eq!(sought, [2.5]);
    }

    #[test]
    fn a_click_beside_the_line_still_opens_the_player() {
        let (mut test, asked) = calm();
        test.click(FREE);
        assert_eq!((seeks(&asked), test.app.now_open), (vec![], true));
    }

    #[test]
    fn a_drag_on_the_line_follows_the_pointer() {
        let (mut test, asked) = calm();
        let y = y(&test);
        press(&mut test, pos2(360.0, y));
        move_to(&mut test, pos2(720.0, y));
        assert_eq!((test.app.scrubbing, test.app.scrub, seeks(&asked)), (true, 100.0, vec![]));
        let_go(&mut test, pos2(720.0, y));
        assert_eq!((seeks(&asked), test.app.now_open), (vec![100.0], false));

        // from a place where the song is not
        press(&mut test, pos2(1080.0, y));
        move_to(&mut test, pos2(1080.0 + TENTH, y));
        assert_eq!(test.app.scrub.round(), 170.0);
    }

    #[test]
    fn a_drag_beside_the_line_moves_from_where_the_song_is() {
        let (mut test, asked) = calm();
        press(&mut test, FREE);
        move_to(&mut test, FREE + vec2(TENTH, 0.0));
        let_go(&mut test, FREE + vec2(TENTH, 0.0));
        assert_eq!(seeks(&asked), [70.0]);
    }

    #[test]
    fn the_handle_shows_with_the_pointer_in_the_lower_part() {
        let (mut test, _asked) = calm();
        let y = y(&test);
        point(&mut test, pos2(700.0, 300.0));
        assert_eq!(*line(&test), Line { y, played_to: Some(360.0), handle: None, mark: None });
        let drawn = point(&mut test, pos2(1080.0, 700.0));
        assert_eq!(line(&test).handle, Some((pos2(360.0, y), 5.0)));
        let Some((x, left, time)) = line(&test).mark.clone() else { panic!("no mark") };
        assert_eq!((x, time.as_str()), (1080.0, "2:30"));
        let text = drawn.texts("2:30")[0];
        assert!((text.center().x - 1080.0).abs() < 1.5 && (text.left() - left).abs() < 1.5, "{text:?}");
        assert!(place(&test, "seek").y_range().contains(text.bottom()) && text.top() > y, "{text:?}");
        point(&mut test, pos2(5.0, y));
        assert!(line(&test).handle.is_some(), "beside the lower part, but on the line");
    }

    #[test]
    fn the_handle_is_larger_while_dragging_and_the_mark_is_gone() {
        let (mut test, _asked) = calm();
        let y = y(&test);
        press(&mut test, pos2(360.0, y));
        move_to(&mut test, pos2(720.0, y));
        frames(&mut test, 2);
        assert_eq!(*line(&test), Line { y, played_to: Some(720.0), handle: Some((pos2(720.0, y), 7.0)), mark: None });
        move_to(&mut test, pos2(720.0, 100.0));
        assert!(line(&test).handle.is_some(), "the drag has left the lower part");
    }

    #[test]
    fn the_handle_sits_where_the_front_crosses_the_line() {
        let (mut test, _asked) = watched_flood();
        test.app.pulse.put(1.0, 1.0, [1.0; BANDS]);
        test.step = 1.0 / 60.0;
        let y = y(&test);
        test.frame(vec![Event::PointerMoved(pos2(900.0, y))]);
        let mut places = Vec::new();
        for _ in 0..30 {
            test.frame(vec![]);
            let (center, _) = line(&test).handle.expect("a handle");
            assert_eq!(Some(center.x), test.app.front_at(SCREEN, y));
            assert_eq!(line(&test).played_to, Some(center.x));
            places.push(center.x);
        }
        assert!(places.iter().any(|x| (x - test.app.front.unwrap()).abs() > 3.0), "the front has no waves: {places:?}");

        let (mut test, _asked) = calm();
        point(&mut test, pos2(900.0, y));
        assert_eq!(line(&test).handle.map(|(center, _)| center.x), test.app.front);
    }

    #[test]
    fn the_time_stays_inside_the_window() {
        let (mut test, _asked) = calm();
        let y = y(&test);
        point(&mut test, pos2(2.0, y));
        assert_eq!(line(&test).mark.as_ref().map(|(x, left, _)| (*x, *left)), Some((2.0, 8.0)));
        let drawn = point(&mut test, pos2(1438.0, y));
        let (x, _, time) = line(&test).mark.clone().unwrap();
        assert_eq!(x, 1438.0);
        let text = drawn.texts(&time)[0];
        // the rectangles of the letters have a soft edge
        assert!(text.right() <= 1432.5 && text.right() > 1425.0, "{text:?}");
    }

    #[test]
    fn without_a_song_there_is_no_line() {
        let (mut test, asked) = calm();
        let y = y(&test);
        test.app.current = None;
        test.click(pos2(720.0, y));
        assert_eq!((test.app.seek_line.clone(), seeks(&asked), test.app.now_open), (None, vec![], false));
    }

    #[test]
    fn a_song_without_a_length_has_a_bare_line() {
        for set in [|app: &mut App| app.duration = 0.0, |app: &mut App| app.finished = true] {
            let (mut test, asked) = calm();
            let y = y(&test);
            set(&mut test.app);
            point(&mut test, pos2(720.0, y));
            assert_eq!(*line(&test), Line { y, ..Line::default() });
            test.click(pos2(720.0, y));
            assert!(seeks(&asked).is_empty());
        }
    }

    #[test]
    fn the_pointer_is_an_arrow_to_both_sides_on_the_line() {
        let (mut test, _asked) = calm();
        let y = y(&test);
        assert_eq!(point(&mut test, pos2(5.0, y)).cursor, CursorIcon::ResizeHorizontal);
        assert_eq!(point(&mut test, pos2(720.0, y)).cursor, CursorIcon::ResizeHorizontal);
        assert_eq!(point(&mut test, FREE).cursor, CursorIcon::PointingHand);
        let title = place(&test, "title").left_center() + vec2(60.0, 0.0);
        assert_eq!(point(&mut test, title).cursor, CursorIcon::PointingHand);
        for from in [FREE, title] {
            press(&mut test, from);
            move_to(&mut test, from + vec2(40.0, 0.0));
            assert!(test.app.scrubbing);
            assert_eq!(test.frame(vec![]).cursor, CursorIcon::ResizeHorizontal, "a drag from {from:?}");
            let_go(&mut test, from + vec2(40.0, 0.0));
        }
    }

    #[test]
    fn the_line_asks_for_no_frames() {
        let (mut test, _asked) = calm();
        test.app.playing = false;
        test.frame(vec![Event::PointerGone]);
        let repaint = frames(&mut test, 60).repaint;
        assert!(repaint > Duration::from_millis(400), "{repaint:?}");
        let y = y(&test);
        point(&mut test, pos2(900.0, y));
        let repaint = frames(&mut test, 60).repaint;
        assert!(line(&test).handle.is_some() && repaint > Duration::from_millis(400), "with the handle: {repaint:?}");
    }

    const WITHOUT_FLOOD: &str = "columns = [\"1fr\"]\nrows = [\"1fr\", \"60\", \"60\", \"24\"]\nlayout = \"\"\"\ncontent\nsettings\ncontrols\nseek\n\"\"\"\n[main.seek]\nstyle = \"line\"";

    #[test]
    fn a_line_outside_a_flood_ends_at_the_place_in_the_song() {
        let mut test = themed(WITHOUT_FLOOD);
        test.app.position = 50.0;
        test.frame(vec![]);
        assert_eq!(line(&test).played_to, Some(360.0));
        let y = y(&test);
        press(&mut test, pos2(360.0, y));
        move_to(&mut test, pos2(720.0, y));
        assert_eq!(line(&test).played_to, Some(720.0), "a drag shows the new place");
    }

    #[test]
    fn what_stands_beside_the_line_keeps_its_clicks() {
        for layout in ["controls seek settings", "seek controls settings"] {
            let mut test = themed(&format!(
                "columns = [\"300\", \"300\", \"1fr\"]\nrows = [\"1fr\", \"60\"]\nlayout = \"\"\"\ncontent content content\n{layout}\n\"\"\"\n[main.seek]\nstyle = \"line\""
            ));
            (test.app.loading, test.app.autoplay) = (Some(2), true);
            let play = test.frame(vec![]).texts(crate::ui::icons::PAUSE)[0].center();
            assert!(place(&test, "seek").y_range().contains(play.y));
            test.click(play);
            assert_eq!((test.app.playing, test.app.position), (false, 100.0), "{layout}");
        }
    }

    #[test]
    fn the_handle_shows_in_the_whole_area_that_says_drag_whatever_group_the_line_is_in() {
        let mut test = themed(
            "columns = [\"1fr\"]\nrows = [\"1fr\", \"60\", \"60\", \"90\"]\nlayout = \"\"\"\ncontent\nsettings\ncontrols\nfoot\n\"\"\"\n\
             [main.foot]\ndrag = \"seek\"\nrows = [\"1fr\", \"24\"]\nlayout = \"\"\"\ntitle\ninner\n\"\"\"\n\
             [main.inner]\nclick = \"play\"\nlayout = \"seek\"\n[main.seek]\nstyle = \"line\"",
        );
        let title = place(&test, "title").center();
        point(&mut test, title);
        assert!(line(&test).handle.is_some());
        point(&mut test, pos2(700.0, 300.0));
        assert!(line(&test).handle.is_none());
    }

    /// What has the keyboard after one press of Tab.
    fn first_focus(test: &mut TestApp) -> Rect {
        let tab = Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        test.frame(vec![tab]);
        frames(test, 2);
        test.ctx.memory(|memory| memory.focused()).and_then(|id| test.ctx.read_response(id)).expect("a focus").rect
    }

    #[test]
    fn tab_goes_to_the_list_on_the_left_first() {
        let (mut test, _asked) = calm();
        let focused = first_focus(&mut test);
        assert!(place(&test, "nav").contains(focused.center()), "{focused:?}");
    }

    #[test]
    fn a_line_in_the_next_row_does_not_change_where_tab_goes() {
        let mut test = themed(
            "columns = [\"1fr\"]\nrow_gap = 0\nrows = [\"60\", \"24\", \"1fr\", \"60\"]\nlayout = \"\"\"\ncontrols\ninner\ncontent\nsettings\n\"\"\"\n\
             [main.inner]\nclick = \"play\"\nlayout = \"seek\"\n[main.seek]\nstyle = \"line\"",
        );
        assert_eq!(place(&test, "controls").bottom(), place(&test, "seek").top());
        let focused = first_focus(&mut test);
        assert!(place(&test, "controls").contains(focused.center()), "{focused:?}");
    }

    /// Beside the line stands a card over the whole height.
    fn beside_a_card() -> TestApp {
        themed(
            "columns = [\"200\", \"1fr\"]\nrows = [\"1fr\", \"60\", \"60\", \"24\"]\nlayout = \"\"\"\nside content\nside settings\nside controls\nside seek\n\"\"\"\n\
             [main.side]\nbackground = \"panel\"\nlayout = \"title\"\n[main.title]\nvalign = \"start\"\n[main.seek]\nstyle = \"line\"",
        )
    }

    #[test]
    fn a_line_that_takes_clicks_beside_itself_can_be_seen_there() {
        let mut test = beside_a_card();
        let (card, y) = (place(&test, "side"), y(&test));
        let drawn = test.frame(vec![]);
        let last = |wanted: &dyn Fn(&Shape) -> bool| drawn.shapes.iter().rposition(|clipped| wanted(&clipped.shape) && clipped.clip_rect.contains(pos2(100.0, y)));
        let ground = last(&|shape| matches!(shape, Shape::Rect(rect) if rect.rect == card)).expect("a card");
        let line = last(&|shape| matches!(shape, Shape::LineSegment { points, .. } if points[0] == pos2(0.0, y))).expect("a line");
        assert!(line > ground, "the card hides the line");
        test.click(pos2(144.0, y));
        assert_eq!(test.app.position.round(), 20.0);
    }

    #[test]
    fn the_pointer_is_an_arrow_in_a_drag_that_starts_beside_the_line() {
        for (style, cursor) in [("line", CursorIcon::ResizeHorizontal), ("bar", CursorIcon::PointingHand)] {
            let mut test = themed(&format!(
                "columns = [\"1fr\", \"400\"]\nrows = [\"1fr\", \"60\", \"60\", \"40\"]\nlayout = \"\"\"\ncontent content\nsettings settings\ncontrols controls\nseek time\n\"\"\"\n\
                 [main.time]\ndrag = \"seek\"\nclick = \"detail\"\n[main.seek]\nstyle = \"{style}\""
            ));
            let from = place(&test, "time").center();
            assert_eq!(point(&mut test, from).cursor, CursorIcon::PointingHand);
            press(&mut test, from);
            move_to(&mut test, from - vec2(TENTH, 0.0));
            assert!(test.app.scrubbing);
            assert_eq!(test.frame(vec![]).cursor, cursor, "{style}");
        }
    }

    #[test]
    fn a_press_on_the_line_jumps_however_long_it_is_held() {
        // drawn all the time, and drawn only when the button is let go
        for (step, held) in [(0.1, 20), (3.0, 0)] {
            let (mut test, asked) = calm();
            let at = pos2(720.0, y(&test));
            press(&mut test, at);
            for _ in 0..held {
                test.frame(vec![]);
            }
            assert_eq!(seeks(&asked), [0.0; 0]);
            test.step = step;
            let_go(&mut test, at);
            assert_eq!((seeks(&asked), test.app.now_open, test.app.scrubbing), (vec![100.0], false, false), "{held}");
        }
    }

    #[test]
    fn a_press_that_is_held_into_the_next_song_does_not_jump() {
        let (mut test, asked) = calm();
        let at = pos2(720.0, y(&test));
        press(&mut test, at);
        frames(&mut test, 20);
        test.app.current = Some(song(3));
        frames(&mut test, 2);
        let_go(&mut test, at);
        assert_eq!(seeks(&asked), [0.0; 0]);
    }

    #[test]
    fn escape_takes_back_a_press_on_the_line() {
        for by in [vec2(0.0, 0.0), vec2(3.0, 0.0), vec2(280.0, -400.0)] {
            for held in [1, 15] {
                let (mut test, asked) = calm();
                let at = pos2(720.0, y(&test));
                press(&mut test, at);
                test.frame(vec![Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
                move_to(&mut test, at + by);
                frames(&mut test, held);
                let_go(&mut test, at + by);
                frames(&mut test, 2);
                assert_eq!((seeks(&asked), test.app.scrubbing), (vec![], false), "{by:?}, held for {held}");
                test.click(at);
                assert_eq!(seeks(&asked), [100.0], "the next click");
            }
        }
    }

    #[test]
    fn a_right_click_on_the_line_opens_the_menu_of_the_song() {
        let (mut test, asked) = calm();
        let y = y(&test);
        test.press(pos2(720.0, y), PointerButton::Secondary);
        assert!(test.frame(vec![]).contains("Add to queue"));
        assert_eq!((seeks(&asked), test.app.now_open), (vec![], false));
    }

    #[test]
    fn a_long_touch_on_the_line_opens_the_menu_and_jumps_nowhere() {
        let (mut test, asked) = calm();
        let pos = pos2(720.0, y(&test));
        let touch = |phase| Event::Touch { device_id: TouchDeviceId(0), id: TouchId(0), phase, pos, force: None };
        test.frame(vec![touch(TouchPhase::Start), Event::PointerMoved(pos), button(pos, PointerButton::Primary, true)]);
        let drawn = frames(&mut test, 15);
        assert!(drawn.contains("Add to queue"));
        test.frame(vec![touch(TouchPhase::End), button(pos, PointerButton::Primary, false), Event::PointerGone]);
        frames(&mut test, 2);
        assert_eq!((seeks(&asked), test.app.scrubbing), (vec![], false));
    }

    /// How many texts are underlined in the cell `name` with the pointer on its text, after the pointer's look
    /// was checked.
    fn underlined(test: &mut TestApp, name: &str) -> usize {
        let pointer = place(test, name).left_center() + vec2(12.0, 0.0);
        let drawn = point(test, pointer);
        // It may have moved.
        let cell = place(test, name);
        assert_eq!(drawn.cursor, CursorIcon::PointingHand, "{name}");
        let is_in_it = |points: &[Pos2; 2]| points[0].y == points[1].y && points[1].x - points[0].x > 12.0 && points.iter().all(|end| cell.expand(1.0).contains(*end));
        drawn.shapes.iter().filter(|clipped| matches!(&clipped.shape, Shape::LineSegment { points, .. } if is_in_it(points))).count()
    }

    #[test]
    fn a_fitted_title_is_not_underlined_where_there_is_a_line() {
        for window in [WINDOW, vec2(860.0, 640.0)] {
            let mut test = listed(window, 40);
            assert_eq!([underlined(&mut test, "title"), underlined(&mut test, "artist")], [0, 1], "{window:?}");
            let large = place(&test, "title").height();
            scroll(&mut test, 100.0);
            assert_eq!(underlined(&mut test, "title"), 0, "{window:?}, on the way");
            let height = place(&test, "title").height();
            assert!(height < large && height > large / 2.0, "{height} of {large}");
            frames(&mut test, 64);
            assert!(place(&test, "title").height() < large / 2.0);
            assert_eq!(underlined(&mut test, "title"), 0, "{window:?}, small");
            let title = place(&test, "title").left_center() + vec2(12.0, 0.0);
            test.click(title);
            assert_eq!(test.app.open_playlist.as_ref().map(|open| open.title.as_str()), Some("Album 2"));
        }
    }

    #[test]
    fn other_titles_are_underlined_as_before() {
        for (size, style, expected) in [("\"fit\"", "line", 0), ("\"fit\"", "bar", 1), ("40", "line", 1), ("40", "bar", 1)] {
            let mut test = themed(&format!(
                "columns = [\"1fr\", \"1fr\"]\nrows = [\"1fr\", \"44\", \"60\", \"80\", \"24\"]\nlayout = \"\"\"\ncontent content\nsettings settings\ncontrols controls\ntitle title\nfoot foot\n\"\"\"\n\
                 [main.title]\nsize = {size}\n[main.foot]\nlayout = \"seek\"\n[main.seek]\nstyle = \"{style}\""
            ));
            assert_eq!(underlined(&mut test, "title"), expected, "{size}, {style}");
        }
        let mut glass = TestApp::new(WINDOW);
        glass.frame(vec![]);
        assert_eq!(underlined(&mut glass, "title"), 1);
    }

    #[test]
    fn a_line_fits_into_every_window() {
        for window in [WINDOW, vec2(960.0, 600.0), vec2(860.0, 640.0), vec2(480.0, 300.0)] {
            let mut test = flood(window);
            let seek = place(&test, "seek");
            assert_eq!(seek.height(), 24.0, "{window:?}");
            let pointer = pos2(window.x - 1.0, seek.top() + 7.0);
            let drawn = point(&mut test, pointer);
            let (_, _, time) = line(&test).mark.clone().unwrap();
            let is_inside = |text: &Rect| Rect::from_min_size(Pos2::ZERO, window).contains_rect(*text);
            assert!(drawn.texts(&time).iter().any(is_inside), "{window:?}");
        }
    }
}
