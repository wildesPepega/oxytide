//! The covers of the queue level in the detail view: they play and remove the songs of the queue.

use eframe::egui::{
    self, pos2, vec2, Align2, FontFamily, FontId, Id, PointerButton, Pos2, Rect, Response, Sense, TextureId, Vec2,
};

use super::stage::Scene;
use super::timeline::{lay_out, pressed_at, Inks, BESIDE_PLAYHEAD, HALF, REACH, TIME};
use super::Want;
use crate::app::{App, COVER_NOW};
use crate::jam::room::EntryId;
use crate::model::Track;
use crate::relief::{self, Cover, Rung};
use crate::theme::look;
use crate::timeline::TOUCHABLE_FAR;
use crate::ui::{self, icons};

/// Songs in the row that are narrower than this have no cover, in points.
const SMALLEST: f32 = 2.0;
/// The side of the button on a cover, and how much of what is seen of the cover it takes at most.
const REMOVE: f32 = 22.0;
const MOST_OF_COVER: f32 = 0.3;
const TEXT: f32 = 14.0;
const NOTHING_LEFT: &str = "No more tracks in the queue.";

/// What the mouse does if it is let go where it was pressed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Target {
    index: usize,
    id: u64,
    /// In a jam. It tells two copies of a song apart.
    entry: Option<EntryId>,
    is_current: bool,
    removes: bool,
}

impl Target {
    fn cover(self) -> Self {
        Self { removes: false, ..self }
    }
}

/// A cover as it was drawn.
pub struct Shown {
    cover: Cover,
    target: Target,
    /// Where the button is that removes the song, while there is one.
    remover: Option<Rect>,
}

pub struct Press {
    on: Target,
    /// The queue at that time, unless it belongs to a jam.
    songs: Vec<u64>,
}

/// What lies there. The areas that egui knows are larger than what is seen of a tilted cover, and overlap.
fn target_at(row: &[Shown], at: Pos2) -> Option<Target> {
    let remover = row.iter().find(|shown| shown.remover.is_some_and(|rect| rect.contains(at)));
    let remover = remover.map(|shown| Target { removes: true, ..shown.target });
    remover.or_else(|| row.iter().rfind(|shown| shown.cover.contains(at)).map(|shown| shown.target))
}

impl App {
    /// The covers of the songs in view on the queue level, and what the mouse does on them. Without a `rung` they
    /// lie flat.
    pub(super) fn queue_covers(&mut self, ui: &egui::Ui, scene: &relief::Scene, rung: Option<Rung>) -> Vec<(Cover, TextureId)> {
        let (mut covers, mut songs, mut row) = (Vec::new(), Vec::new(), Vec::new());
        for away in self.stage.places() {
            let Some((index, id)) = self.stage.scene.as_ref().and_then(|scene| scene.span(away)).map(|span| (span.index, span.id)) else { continue };
            let is_current = away == 0;
            let song = self.current.as_ref().filter(|_| is_current).or_else(|| self.queue.get(index));
            let Some(song) = song.filter(|song| song.id == id).cloned() else { continue };
            let Some(on_axis) = self.stage.on_axis(away, id).filter(|(_, width)| *width >= SMALLEST) else { continue };
            let cover = relief::cover(scene, away as f32, self.stage.risen(away, id), Some(on_axis), rung.unwrap_or(Rung::Plain));
            let cover = if rung.is_some() { cover } else { cover.laid_flat() };
            if let Some(url) = song.cover_url(COVER_NOW).filter(|_| self.loaded_cover(&song).is_none()) {
                self.request_cover(&url);
            }
            covers.extend(self.relief_picture(ui.ctx(), &song).map(|picture| (cover, picture)));
            let target = Target { index, id, entry: self.jam_entry_at(index), is_current, removes: false };
            row.push(Shown { cover, target, remover: None });
            songs.push(song);
        }
        #[cfg(test)]
        {
            self.stage.drawn = row.iter().map(|shown| (shown.target.id, shown.cover)).collect();
        }
        self.touch_row(ui, row, &songs);
        covers
    }

    fn touch_row(&mut self, ui: &egui::Ui, mut row: Vec<Shown>, songs: &[Track]) {
        let pointed = ui.input(|input| input.pointer.latest_pos()).and_then(|at| {
            let remover = target_at(&self.stage.row, at).filter(|target| target.removes);
            remover.or_else(|| target_at(&row, at))
        });
        // while the button is down, everything stays as it was pressed
        let pointed = self.stage.press.as_ref().map(|press| press.on).or(pointed);
        let pointed = pointed.and_then(|target| row.iter().position(|shown| shown.target == target.cover()));
        let mut places = Vec::new();
        // the last one lies on top
        for place in (0..row.len()).filter(|place| Some(*place) != pointed).chain(pointed) {
            let Shown { cover, target, .. } = row[place];
            let id = Id::new(("queue cover", target.id, target.index, target.entry));
            places.push((ui.interact(cover.body(), id, Sense::click()), target));
        }
        if let Some((place, (resp, _))) = pointed.zip(places.last().cloned()) {
            let remover = self.touch_pointed(ui, &mut row[place], &songs[place], resp);
            places.extend(remover.map(|resp| (resp, Target { removes: true, ..row[place].target })));
        }
        let last = std::mem::replace(&mut self.stage.row, row);
        self.take_press(ui, &last, &places);
    }

    /// Returns the button to remove the song, if it can be removed.
    fn touch_pointed(&self, ui: &egui::Ui, shown: &mut Shown, song: &Track, resp: Response) -> Option<Response> {
        let Target { index, is_current, .. } = shown.target;
        let is_pointed = self.stage.press.is_some() || ui::is_pointed_at(ui, resp.rect);
        // the queue never drops the song that it is at, which in a jam can be a later one than the one that is heard
        let remover = (is_pointed && !is_current && index != self.queue_index).then(|| {
            let seen = resp.rect.intersect(ui.ctx().screen_rect());
            let side = REMOVE.min(MOST_OF_COVER * seen.width()).max(0.0);
            let center = seen.shrink(side / 2.0).clamp(shown.cover.place(0.7, 0.7));
            let rect = Rect::from_center_size(center, Vec2::splat(side));
            shown.remover = Some(rect);
            ui.interact(rect, resp.id.with("remove"), Sense::click())
        });
        remover.iter().chain([&resp]).for_each(ui::pointer_on_hover);
        if resp.hovered() {
            let mut text = format!("{} · {}", song.title, song.artist_name());
            if let Some(name) = self.jam_added_by(index) {
                text += &format!("\nadded by {name}");
            }
            resp.on_hover_text(text);
        }
        remover
    }

    /// After the covers were drawn.
    pub(super) fn paint_remover(&self, ui: &egui::Ui) {
        let Some(rect) = self.stage.row.iter().find_map(|shown| shown.remover) else { return };
        let l = look();
        ui.painter().circle(rect.center(), rect.width() / 2.0, l.panel_solid, l.outline());
        let color = if ui::is_pointed_at(ui, rect) { l.danger } else { l.text };
        ui::paint_icon(ui.painter(), rect.center(), icons::X, 0.6 * rect.width(), color, FontFamily::Proportional);
    }

    /// `last`: the covers of the frame before, which are those that were seen when the button went down. A click
    /// counts only if everything about its song still is as it was then.
    fn take_press(&mut self, ui: &egui::Ui, last: &[Shown], places: &[(Response, Target)]) {
        if let Some(at) = ui.input(|input| input.events.iter().rev().find_map(pressed_at)) {
            let is_on_row = places.iter().any(|(resp, _)| resp.is_pointer_button_down_on() || resp.clicked());
            let songs = if self.in_jam() { Vec::new() } else { self.queue.iter().map(|song| song.id).collect() };
            self.stage.press = target_at(last, at).filter(|_| is_on_row).map(|on| Press { on, songs });
        }
        let Some((resp, target)) = places.iter().find(|(resp, _)| resp.clicked()) else { return };
        let target = if resp.clicked_by(PointerButton::Primary) {
            let Some(Press { on, songs }) = self.stage.press.take() else { return };
            // songs may have been added at the end
            let is_same_queue = songs.len() <= self.queue.len() && songs.iter().zip(&self.queue).all(|(id, song)| *id == song.id);
            Some(on).filter(|on| is_same_queue && places.iter().any(|(_, target)| target == on))
        } else {
            Some(*target)
        };
        self.wants.extend(target.and_then(|target| self.want_of(target)));
    }

    fn want_of(&self, Target { index, id, entry, is_current, removes }: Target) -> Option<Want> {
        if removes {
            return Some(Want::Remove { index, id });
        }
        if !is_current {
            return Some(Want::Jump { index, id });
        }
        // the room may be at another song already, and that one would pause
        let is_ahead = self.in_jam() && self.jam_current().is_some_and(|(current, _)| Some(current) != entry);
        (!is_ahead).then_some(Want::Play)
    }

    /// Whether that song of the queue is where it was.
    pub(super) fn has_song(&self, index: usize, id: u64) -> bool {
        self.queue.get(index).is_some_and(|song| song.id == id)
    }

    /// Removes everything after the current song.
    pub(super) fn clear_queue(&mut self) {
        let mut indices = self.upcoming();
        indices.sort_unstable_by(|a, b| b.cmp(a));
        for index in indices {
            self.queue_remove(index);
        }
    }

    /// `area` is that of the timeline.
    pub(super) fn queue_texts(&mut self, ui: &egui::Ui, area: Rect) {
        let Some(scene) = &self.stage.scene else { return };
        let far = scene.far(&self.stage.view);
        if far <= TOUCHABLE_FAR {
            return;
        }
        let has_more = self.place() + 1 < self.queue.len();
        let inks = Inks::new();
        let galley = lay_out(ui.painter(), if has_more { "Clear" } else { NOTHING_LEFT }, FontId::new(TEXT, FontFamily::Proportional));
        let right = area.right() - scene.now.margins[1];
        let behind = pos2(self.end_of_row(scene) + BESIDE_PLAYHEAD, area.center().y - galley.size().y / 2.0);
        let is_behind = !has_more && behind.x + galley.size().x <= right;
        let rect = if is_behind {
            Rect::from_min_size(behind, galley.size())
        } else {
            // above the time at the playhead, which can come this far
            let half = (ui.ctx().screen_rect().height() * HALF.end()).min(area.height() / 2.0);
            let bottom = (area.center().y - half - BESIDE_PLAYHEAD - TIME).max(area.top() - REACH + galley.size().y);
            Align2::RIGHT_BOTTOM.anchor_size(pos2(right, bottom), galley.size())
        };
        let ink = if has_more {
            let resp = ui.interact(rect.expand2(vec2(8.0, 4.0)), Id::new("clear the queue"), Sense::click());
            ui::pointer_on_hover(&resp);
            if resp.clicked() {
                self.wants.push(Want::ClearQueue);
            }
            if resp.hovered() || resp.has_focus() { inks.text } else { inks.text.gamma_multiply(0.75) }
        } else {
            inks.text.gamma_multiply(0.75)
        };
        if scene.has_relief && !is_behind {
            ui.painter().rect_filled(rect.expand2(vec2(6.0, 2.0)), 5.0, inks.shade.gamma_multiply(far));
        }
        ui.painter().galley_with_override_text_color(rect.min, galley, ink.gamma_multiply(far));
    }

    fn end_of_row(&self, scene: &Scene) -> f32 {
        scene.axis.spans.last().map_or(0.0, |span| scene.reach(&self.stage.view, span).max)
    }

    /// In place of blocks, where there are no shaders.
    pub(super) fn paint_flat(ui: &egui::Ui, covers: &[(Cover, TextureId)]) {
        for (cover, picture) in covers {
            let size = Vec2::splat(cover.size);
            egui::Image::new((*picture, size)).paint_at(ui, Rect::from_center_size(cover.center, size));
        }
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{pos2, Event, Modifiers, PointerButton, Pos2, Rect};

    use super::super::detail::tests::{detailed, load};
    use super::super::timeline::tests::VIEW;
    use crate::app::jam::tests::in_jam;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::jam::room::Op;
    use crate::relief_gl::State;
    use crate::theme::read::read;
    use crate::timeline::{Level, Wish};
    use crate::ui::icons;

    const NOTHING_LEFT: &str = "No more tracks in the queue.";

    fn frames(test: &mut TestApp, count: usize) -> Drawn {
        for _ in 1..count {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    fn at_rest_on(test: &mut TestApp, level: Level) {
        test.app.stage.painter.set_state(State::Works);
        test.app.stage.view.wish(Wish::Level(level));
        frames(test, 400);
    }

    /// Paused in the second of these songs, with everything at rest.
    fn queue_of(ids: &[u64]) -> TestApp {
        let mut test = detailed(VIEW);
        for id in ids {
            load(&mut test, *id, 750);
        }
        test.app.queue = ids.iter().copied().map(song).collect();
        test.step = 1.0 / 60.0;
        // nothing is heard in a test, but a song that still loads is told what to do then
        (test.app.loading, test.app.autoplay, test.app.playing) = (Some(2), true, true);
        at_rest_on(&mut test, Level::Queue);
        test
    }

    fn jamming() -> (TestApp, impl FnMut() -> Vec<Op>) {
        let (mut test, mut ops) = in_jam(4);
        test.pick(read(&format!("format = 2\nname = \"Test\"\n[detail]\n{VIEW}")).unwrap());
        (test.app.now_open, test.app.playing, test.step) = (true, false, 1.0 / 60.0);
        test.frame(vec![]);
        for id in 1..=4 {
            load(&mut test, id, 750);
        }
        at_rest_on(&mut test, Level::Queue);
        ops();
        (test, ops)
    }

    fn queue(test: &TestApp) -> Vec<u64> {
        test.app.queue.iter().map(|song| song.id).collect()
    }

    /// The index of the current song, its id, and whether it plays.
    fn plays(test: &TestApp) -> (usize, u64, bool) {
        (test.app.queue_index, test.app.current.as_ref().unwrap().id, test.app.playing)
    }

    /// The covers from left to right.
    fn bodies(test: &TestApp) -> Vec<(u64, Rect)> {
        let mut covers: Vec<_> = test.app.stage.drawn.iter().map(|(id, cover)| (*id, cover.body())).collect();
        covers.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
        covers
    }

    /// The middle of the cover that is so many places from the left.
    fn on_cover(test: &TestApp, place: usize) -> Pos2 {
        bodies(test)[place].1.center()
    }

    /// The buttons on the covers. The close button of a drawer has the same icon.
    fn removers(drawn: &Drawn, test: &TestApp) -> Vec<Pos2> {
        let covers = bodies(test);
        let icons = drawn.texts(icons::X).into_iter().map(|icon| icon.center());
        icons.filter(|at| covers.iter().any(|(_, cover)| cover.contains(*at))).collect()
    }

    /// Points at a cover and says where its button is.
    fn remover(test: &mut TestApp, place: usize) -> Pos2 {
        let cover = on_cover(test, place);
        test.frame(vec![Event::PointerMoved(cover)]);
        let drawn = frames(test, 2);
        let found = removers(&drawn, test);
        assert!(found.len() == 1 && bodies(test)[place].1.contains(found[0]), "{found:?} at {place}");
        found[0]
    }

    fn button(pos: Pos2, pressed: bool) -> Vec<Event> {
        vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]
    }

    #[test]
    fn a_click_on_a_cover_plays_that_song() {
        for (place, id) in [(0, 1), (2, 3), (3, 4)] {
            let mut test = queue_of(&[1, 2, 3, 4]);
            let cover = on_cover(&test, place);
            test.click(cover);
            assert_eq!(plays(&test), (place, id, true));
            assert_eq!((queue(&test), test.app.position), (vec![1, 2, 3, 4], 0.0));
        }
    }

    #[test]
    fn a_click_on_the_current_cover_pauses() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        for is_playing in [false, true] {
            let cover = on_cover(&test, 1);
            test.click(cover);
            assert_eq!(plays(&test), (1, 2, is_playing));
        }
    }

    /// The areas of tilted covers overlap, so every part of a cover has to be its own.
    #[test]
    fn a_click_reaches_the_cover_that_is_seen_there() {
        for place in [0, 2, 3] {
            for (x, y) in [(0.95, 0.95), (0.95, -0.95), (-0.95, 0.95), (-0.95, -0.95)] {
                for is_there_before in [false, true] {
                    let mut test = queue_of(&[1, 2, 3, 4, 5, 6, 7, 8, 9]);
                    let id = place as u64 + 1;
                    let cover = test.app.stage.drawn.iter().find(|(own, _)| *own == id).unwrap().1;
                    let at = cover.place(x, y);
                    if is_there_before {
                        test.frame(vec![Event::PointerMoved(at)]);
                        frames(&mut test, 2);
                    }
                    let is_on_button = test.app.stage.row.iter().any(|shown| shown.remover.is_some_and(|rect| rect.contains(at)));
                    test.frame(button(at, true));
                    test.frame(button(at, false));
                    let seen = plays(&test);
                    if is_on_button {
                        assert!(is_there_before && !queue(&test).contains(&id) && seen.1 == 2, "{x}, {y}: {seen:?}");
                        continue;
                    }
                    // the blocks of the current song can hide a corner of the next one
                    assert!(seen == (place, id, true) || (place == 2 && x < 0.0 && seen.1 == 2), "{x}, {y}: {seen:?}");
                    assert_eq!(queue(&test).len(), 9);
                }
            }
        }
    }

    #[test]
    fn a_click_works_without_shaders_and_before_the_covers_are_there() {
        let flat = queue_of(&[1, 2, 3, 4]);
        flat.app.stage.painter.set_state(State::Failed);
        let mut late = queue_of(&[1, 2, 3, 4]);
        late.app.textures.clear();
        for mut test in [flat, late] {
            frames(&mut test, 2);
            let x = remover(&mut test, 2);
            test.click(x);
            assert_eq!((queue(&test), plays(&test)), (vec![1, 2, 4], (1, 2, true)));
            frames(&mut test, 200);
            let last = on_cover(&test, 2);
            test.click(last);
            assert_eq!(plays(&test), (2, 4, true));
        }
    }

    #[test]
    fn without_shaders_every_cover_is_a_picture() {
        use super::super::detail::tests::pictures;
        let mut test = queue_of(&[1, 2, 3, 4]);
        let wanted = [1, 2, 3, 4].map(|id| load(&mut test, id, 750));
        test.app.stage.painter.set_state(State::Failed);
        let drawn = frames(&mut test, 2);
        let mut found: Vec<_> = pictures(&drawn).into_iter().map(|(_, id)| id).filter(|id| wanted.contains(id)).collect();
        found.sort();
        assert_eq!(found, wanted);
    }

    #[test]
    fn pointing_at_a_cover_shows_a_button_that_removes_it() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        test.frame(vec![Event::PointerMoved(pos2(5.0, 100.0))]);
        let drawn = frames(&mut test, 2);
        assert_eq!(removers(&drawn, &test), []);
        let current = on_cover(&test, 1);
        test.frame(vec![Event::PointerMoved(current)]);
        let drawn = frames(&mut test, 2);
        assert_eq!(removers(&drawn, &test), [], "the current song stays");

        let x = remover(&mut test, 2);
        let cover = bodies(&test)[2].1;
        assert!(x.x > cover.center().x && x.y < cover.center().y - 0.2 * cover.height(), "{x} on {cover}");
        test.click(x);
        assert_eq!((queue(&test), plays(&test)), (vec![1, 2, 4], (1, 2, true)));
    }

    #[test]
    fn the_button_leaves_most_of_a_narrow_cover_to_the_song() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        test.app.queue[2].duration = 12;
        frames(&mut test, 400);
        let cover = bodies(&test)[2].1;
        assert!(cover.width() < 40.0, "{cover}");
        remover(&mut test, 2);
        test.click(cover.center());
        assert_eq!((queue(&test), plays(&test)), (vec![1, 2, 3, 4], (2, 3, true)));
    }

    #[test]
    fn the_previous_song_can_be_played_and_removed() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        let x = remover(&mut test, 0);
        test.click(x);
        assert_eq!((queue(&test), plays(&test)), (vec![2, 3, 4], (0, 2, true)));

        let mut test = queue_of(&[1, 2, 3, 4]);
        let cover = on_cover(&test, 0);
        test.click(cover);
        assert_eq!(plays(&test), (0, 1, true));
    }

    #[test]
    fn a_shuffled_queue_plays_and_removes_what_is_seen() {
        for removes in [false, true] {
            let mut test = queue_of(&[1, 2, 3, 4]);
            (test.app.cfg.shuffle, test.app.shuffle_order, test.app.shuffle_pos) = (true, vec![3, 1, 0, 2], 1);
            frames(&mut test, 400);
            assert_eq!(bodies(&test).iter().map(|(id, _)| *id).collect::<Vec<_>>(), [4, 2, 1, 3]);
            if removes {
                let x = remover(&mut test, 2);
                test.click(x);
                assert_eq!((queue(&test), plays(&test)), (vec![2, 3, 4], (0, 2, true)));
            } else {
                let cover = on_cover(&test, 2);
                test.click(cover);
                assert_eq!((plays(&test), test.app.shuffle_pos), ((0, 1, true), 2));
            }
        }
    }

    #[test]
    fn clear_empties_what_is_to_come_and_keeps_the_song() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        let drawn = test.frame(vec![]);
        let clear = drawn.texts("Clear");
        let area = test.app.stage.scene.as_ref().unwrap().area;
        assert!(clear.len() == 1 && !drawn.contains(NOTHING_LEFT), "{clear:?}");
        assert!(clear[0].right() > area.right() - 60.0 && clear[0].bottom() < area.center().y, "{clear:?} in {area}");
        test.click(clear[0].center());
        assert_eq!((queue(&test), plays(&test)), (vec![1, 2], (1, 2, true)));
        let drawn = frames(&mut test, 2);
        assert!(!drawn.contains("Clear") && drawn.contains(NOTHING_LEFT));
    }

    #[test]
    fn an_empty_queue_says_so() {
        // the current song reaches to the end of the row, or leaves room behind it
        for length in [40.0, 200.0] {
            let mut test = queue_of(&[1, 2]);
            test.app.duration = length;
            let drawn = frames(&mut test, 400);
            let said = drawn.texts(NOTHING_LEFT);
            let scene = test.app.stage.scene.as_ref().unwrap();
            let end = scene.reach(&test.app.stage.view, &scene.axis.spans[1]).max;
            assert!(said.len() == 1 && said[0].right() < 1440.0, "{said:?}");
            let stands_behind = said[0].left() > end && said[0].y_range().contains(scene.area.center().y);
            assert_eq!(stands_behind, 1440.0 - end > 300.0, "{said:?} behind {end}");
        }
        let mut test = queue_of(&[1, 2]);
        at_rest_on(&mut test, Level::Song);
        assert!(!test.frame(vec![]).contains(NOTHING_LEFT));
    }

    #[test]
    fn a_click_never_reaches_another_song_than_the_one_pressed() {
        // a cover or its button, and how the queue changes under it
        type Change = fn(&mut TestApp);
        let changes: [(&str, &[u64], Change); 5] = [
            ("the song before it goes", &[1, 2, 3, 4, 5, 6], |test| test.app.queue_remove(2)),
            ("it goes itself", &[1, 2, 3, 4, 5, 6], |test| test.app.queue_remove(3)),
            ("a twin before it goes", &[1, 2, 7, 7, 7, 7], |test| test.app.queue_remove(2)),
            ("another song comes before it", &[1, 2, 3, 4, 5, 6], |test| test.app.queue.insert(2, song(9))),
            ("another queue", &[1, 2, 3, 4, 5, 6], |test| test.app.queue = [1, 2, 4, 4, 5].map(song).into()),
        ];
        for (what, ids, change) in changes {
            for removes in [false, true] {
                for waits in [0, 30] {
                    let mut test = queue_of(ids);
                    let place = if removes { remover(&mut test, 3) } else { on_cover(&test, 3) };
                    test.frame(button(place, true));
                    change(&mut test);
                    let left = queue(&test);
                    (0..waits).for_each(|_| drop(test.frame(vec![])));
                    test.frame(button(place, false));
                    frames(&mut test, 2);
                    assert_eq!((queue(&test), plays(&test)), (left, (1, 2, true)), "{what}, removes: {removes}, waits: {waits}");
                }
            }
        }
    }

    #[test]
    fn a_click_counts_although_songs_are_added_at_the_end() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        let cover = on_cover(&test, 2);
        test.frame(button(cover, true));
        test.app.queue.push(song(5));
        test.frame(button(cover, false));
        assert_eq!(plays(&test), (2, 3, true));
    }

    #[test]
    fn a_click_means_what_it_meant_when_the_button_went_down() {
        use super::super::detail::tests::play;
        // the song pressed is the current one by then: it must not pause
        let mut test = queue_of(&[1, 2, 3, 4]);
        let cover = on_cover(&test, 2);
        test.frame(button(cover, true));
        play(&mut test, 3);
        test.frame(button(cover, false));
        assert_eq!((plays(&test), test.app.stage.press.is_none()), ((2, 3, true), true));

        // it was the current one: the next one must not pause, and it must not start anew
        let mut test = queue_of(&[1, 2, 3, 4]);
        let cover = on_cover(&test, 1);
        test.frame(button(cover, true));
        play(&mut test, 3);
        test.frame(button(cover, false));
        assert_eq!(plays(&test), (2, 3, true));
    }

    #[test]
    fn another_button_that_is_down_moves_no_click_to_another_song() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        let (first, second) = (on_cover(&test, 2), on_cover(&test, 3));
        let other = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(first)]);
        test.frame(vec![other(first, true)]);
        test.frame(button(second, true));
        test.frame(button(second, false));
        test.frame(vec![other(second, false)]);
        assert_ne!(plays(&test).1, 3);
    }

    #[test]
    fn the_same_song_twice_in_the_queue_is_two_covers() {
        for place in [2, 3, 5] {
            let mut test = queue_of(&[1, 2, 3, 3, 4, 3]);
            let drawn = test.frame(vec![]);
            assert!(!drawn.contains("widget ID"), "egui complains about an id");
            let x = remover(&mut test, place);
            test.click(x);
            let mut left = vec![1, 2, 3, 3, 4, 3];
            left.remove(place);
            assert_eq!(queue(&test), left);

            let mut test = queue_of(&[1, 2, 3, 3, 4, 3]);
            let cover = on_cover(&test, place);
            test.click(cover);
            assert_eq!(plays(&test), (place, 3, true));
        }
    }

    #[test]
    fn covers_do_nothing_on_the_song_level() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        at_rest_on(&mut test, Level::Song);
        let drawn = test.frame(vec![Event::PointerMoved(pos2(720.0, 320.0))]);
        assert!(!drawn.contains("Clear") && !drawn.contains(icons::X));
        for beside in [pos2(3.0, 320.0), pos2(1437.0, 320.0)] {
            test.click(beside);
            assert_eq!((queue(&test), plays(&test)), (vec![1, 2, 3, 4], (1, 2, true)));
        }
        test.click(pos2(720.0, 320.0));
        assert_eq!((queue(&test), plays(&test)), (vec![1, 2, 3, 4], (1, 2, false)));
    }

    #[test]
    fn the_covers_do_the_same_when_they_lie_flat() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        test.app.cfg.cover_relief = false;
        frames(&mut test, 200);
        let x = remover(&mut test, 2);
        test.click(x);
        assert_eq!(queue(&test), [1, 2, 4]);
        let cover = on_cover(&test, 1);
        test.click(cover);
        assert_eq!(plays(&test), (1, 2, false));
    }

    #[test]
    fn a_cover_says_which_song_it_is_and_who_added_it() {
        let hovered = |test: &mut TestApp| {
            let cover = on_cover(test, 2);
            test.frame(vec![Event::PointerMoved(cover)]);
            frames(test, 120)
        };
        assert!(hovered(&mut queue_of(&[1, 2, 3, 4])).contains("Song 3 · Artist 3"));
        assert!(hovered(&mut jamming().0).contains("Song 3 · Artist 3\nadded by someone who left"));
    }

    #[test]
    fn in_a_jam_the_room_is_asked() {
        let (mut test, mut ops) = jamming();
        let cover = on_cover(&test, 2);
        test.click(cover);
        let asked = ops();
        assert!(matches!(asked[..], [Op::PlayEntry { entry: (_, 3), pos: 0.0, play: true }]), "{asked:?}");
        let x = remover(&mut test, 3);
        test.click(x);
        let asked = ops();
        assert!(matches!(asked[..], [Op::Remove { entry: (_, 4) }]), "{asked:?}");
        let cover = on_cover(&test, 1);
        test.click(cover);
        let asked = ops();
        assert!(matches!(asked[..], [Op::Resume { expect: (_, 2), .. }]), "{asked:?}");
    }

    /// Another member removes this entry.
    fn is_removed(test: &mut TestApp, entry: u32) {
        let state = test.app.jam.as_ref().unwrap();
        let (mut room, clock) = (crate::jam::room::Room::clone(&state.room), state.clock);
        room.queue.retain(|own| own.id.1 != entry);
        test.app.jam_room(std::sync::Arc::new(room), clock);
    }

    #[test]
    fn in_a_jam_a_click_never_reaches_another_entry_than_the_one_pressed() {
        for twins in [false, true] {
            for removes in [false, true] {
                for waits in [0, 30] {
                    let (mut test, mut ops) = jamming();
                    if twins {
                        let state = test.app.jam.as_ref().unwrap();
                        let (mut room, clock) = (crate::jam::room::Room::clone(&state.room), state.clock);
                        room.queue.iter_mut().skip(2).for_each(|entry| entry.track = song(3));
                        let mut last = room.queue[3].clone();
                        last.id.1 = 5;
                        room.queue.push(last);
                        test.app.jam_room(std::sync::Arc::new(room), clock);
                        frames(&mut test, 400);
                    }
                    let place = if removes { remover(&mut test, 3) } else { on_cover(&test, 3) };
                    ops();
                    test.frame(button(place, true));
                    is_removed(&mut test, 3);
                    (0..waits).for_each(|_| drop(test.frame(vec![])));
                    test.frame(button(place, false));
                    frames(&mut test, 2);
                    let asked = ops();
                    assert!(!asked.iter().any(|op| matches!(op, Op::PlayEntry { .. } | Op::Remove { .. })), "{asked:?}, twins: {twins}, removes: {removes}, waits: {waits}");
                }
            }
        }
    }

    #[test]
    fn a_room_that_is_ahead_is_not_paused_by_the_cover_that_is_heard() {
        let (mut test, mut ops) = jamming();
        test.app.current = Some(song(1));
        frames(&mut test, 400);
        ops();
        let heard = on_cover(&test, 0);
        test.click(heard);
        let asked = ops();
        assert!(asked.is_empty(), "{asked:?}");
        // the room stays at the song that it plays, and what is heard has no button either
        for place in [0, 1] {
            test.frame(vec![Event::PointerMoved(on_cover(&test, place))]);
            let drawn = frames(&mut test, 2);
            assert_eq!(removers(&drawn, &test), []);
        }
    }

    #[test]
    fn in_a_jam_a_click_counts_although_a_later_entry_goes() {
        let (mut test, mut ops) = jamming();
        let cover = on_cover(&test, 2);
        test.frame(button(cover, true));
        is_removed(&mut test, 4);
        test.frame(button(cover, false));
        let asked = ops();
        assert!(asked.iter().any(|op| matches!(op, Op::PlayEntry { entry: (_, 3), .. })), "{asked:?}");
    }

    #[test]
    fn a_press_that_was_no_click_is_forgotten() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        let cover = on_cover(&test, 2);
        test.frame(button(cover, true));
        test.frame(button(pos2(5.0, 5.0), false));
        frames(&mut test, 2);
        assert_eq!((queue(&test), plays(&test)), (vec![1, 2, 3, 4], (1, 2, true)));
        remover(&mut test, 3);
    }

    #[test]
    fn the_keyboard_plays_and_pauses() {
        use eframe::egui::Key;
        let mut test = queue_of(&[1, 2, 3, 4]);
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        for _ in 0..60 {
            test.frame(vec![key(Key::Tab)]);
            test.frame(vec![key(Key::Enter)]);
            test.frame(vec![]);
            if plays(&test).1 != 2 {
                return;
            }
        }
        panic!("the focus never came to the cover of another song");
    }

    #[test]
    fn a_song_that_is_gone_is_not_played_from_a_second() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        test.app.play_from(2, 4, 50.0);
        test.app.play_from(9, 4, 50.0);
        assert_eq!(plays(&test), (1, 2, true));
        test.app.play_from(3, 4, 50.0);
        assert_eq!((plays(&test), test.app.position), ((3, 4, true), 50.0));

        let (mut test, mut ops) = jamming();
        test.app.play_from(2, 4, 50.0);
        let asked = ops();
        assert!(asked.is_empty(), "{asked:?}");
    }
}
