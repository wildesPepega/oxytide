//! The covers of the queue level in the detail view: they play and remove the songs of the queue.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, Event, FontFamily, FontId, Galley, Id, LayerId, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rangef, Rect, Response,
    Sense, TextureId, UiBuilder, Vec2,
};

use super::drawer::Drawer;
use super::queue::PLAYING_FROM;
use super::stage::Scene;
use super::timeline::{lay_out, pressed_at, Inks, BESIDE_PLAYHEAD, HALF, NOTCH, REACH, TIME};
use super::Want;
use crate::app::{App, COVER_NOW};
use crate::jam::room::EntryId;
use crate::model::Track;
use crate::relief::{self, Cover, Rung};
use crate::theme::layout::{inside, Placed, What};
use crate::theme::look;
use crate::theme::parts::Element;
use crate::timeline::{Axis, Level, Span, Wish, TOUCHABLE_FAR};
use crate::ui::{self, icons};

/// Songs in the row that are narrower than this have no cover, in points.
const SMALLEST: f32 = 2.0;
/// That are asked for in a frame, besides the current one.
const MOST_COVERS: usize = 12;
/// The side of the button on a cover, and how much of what is seen of the cover it takes at most.
const REMOVE: f32 = 22.0;
const MOST_OF_COVER: f32 = 0.3;
/// About as many as fit into the window, and how wide they have to be for their covers to be hit.
const SONGS_IN_VIEW: f32 = 9.0;
const LEAST_SONG: f32 = 20.0;
/// Below this the waveform cannot be told from a line.
const LEAST_TIMELINE: f32 = 16.0;
/// In seconds. Desktops allow 0.4 to 0.5, egui only 0.3.
const DOUBLE_CLICK: f64 = 0.5;
const TEXT: f32 = 14.0;
const NOTHING_LEFT: &str = "No more tracks in the queue.";
/// Between "List" and "Clear".
const TEXT_GAP: f32 = 16.0;
/// For "Playing from" and the first letters of the name.
const LEAST_ROOM: f32 = 140.0;
/// Takes clicks as well.
const AROUND_TEXT: Vec2 = vec2(8.0, 4.0);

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

/// The mouse button went down on the row, maybe between the covers.
pub struct Press {
    at: Pos2,
    /// Where the pointer was when the row last followed it.
    pointer: f32,
    /// From then on it is no click, wherever the button is let go.
    pub is_drag: bool,
    on: Option<Target>,
    /// The queue at that time, unless it belongs to a jam.
    songs: Vec<u64>,
}

/// What lies there. The areas that egui knows are larger than what is seen of a tilted cover, and overlap.
fn target_at(row: &[Shown], at: Pos2) -> Option<Target> {
    let remover = row.iter().find(|shown| shown.remover.is_some_and(|rect| rect.contains(at)));
    let remover = remover.map(|shown| Target { removes: true, ..shown.target });
    remover.or_else(|| row.iter().rfind(|shown| shown.cover.contains(at)).map(|shown| shown.target))
}

/// Where the button is that removes the song. `seen` is the part of the cover that takes the mouse.
fn remover_on(cover: &Cover, seen: Rect) -> Option<Rect> {
    // in whole points, as every size of an icon is a font of its own
    let side = REMOVE.min(MOST_OF_COVER * seen.width()).min(seen.height()).floor();
    if side < 1.0 {
        return None;
    }
    let room = seen.shrink(side / 2.0);
    Some(Rect::from_center_size(cover.place(0.7, 0.7).min(room.max).max(room.min), Vec2::splat(side)))
}

/// Whether the row on the queue level can do what the queue does: whether a cover of usual width has its button.
pub(super) fn has_room_for_row(placed: &[Placed], window: Vec2) -> bool {
    let area = |element| {
        placed.iter().find_map(|Placed { cell, rect }| match &cell.what {
            What::Piece(piece) if piece.element == element => Some(inside(*rect, &piece.style.padding, window)),
            _ => None,
        })
    };
    let (Some(relief), Some(timeline)) = (area(Element::Relief), area(Element::Timeline)) else { return false };
    let width = timeline.width() / SONGS_IN_VIEW;
    if width < LEAST_SONG || timeline.height() < LEAST_TIMELINE {
        return false;
    }
    let scene = relief::Scene { window, area: relief.y_range(), focus: 0.0, closeness: 0.0, far: 1.0, mouse: Vec2::ZERO, time: 0.0 };
    let body = relief::cover(&scene, 0.0, 0.0, Some((window.x / 2.0, width)), Rung::Plain).body();
    let seen = body.y_range().intersection(relief.y_range()).intersection(Rangef::new(0.0, window.y));
    seen.span() >= REMOVE.min(body.height() / 2.0)
}

/// Where the pointer is with this event. `None` when the button is let go, as that ends a drag.
fn before_release(event: &Event) -> Option<Option<Pos2>> {
    match event {
        Event::PointerButton { button: PointerButton::Primary, pressed: false, .. } => None,
        Event::PointerMoved(at) => Some(Some(*at)),
        _ => Some(None),
    }
}

/// The points that `event` scrolls to the right. With Shift every wheel turns sideways.
fn sideways(event: &Event, width: f32) -> f32 {
    let Event::MouseWheel { unit, delta, modifiers } = event else { return 0.0 };
    let others = Modifiers { shift: false, ..*modifiers };
    if others.any() || !modifiers.shift && delta.x.abs() <= delta.y.abs() {
        return 0.0;
    }
    let turned = if modifiers.shift { delta.x + delta.y } else { delta.x };
    match unit {
        MouseWheelUnit::Point => turned,
        MouseWheelUnit::Line => turned * NOTCH,
        MouseWheelUnit::Page => turned * width,
    }
}

impl App {
    /// The covers of the songs in view on the queue level, and what the mouse does on them. Without a `rung` they
    /// lie flat.
    pub(super) fn queue_covers(&mut self, ui: &egui::Ui, scene: &relief::Scene, rung: Option<Rung>) -> Vec<(Cover, TextureId)> {
        // before the covers, which lie on it
        let ground = Rect::from_x_y_ranges(ui.ctx().screen_rect().x_range(), scene.area);
        let ground = ui.interact(ground, Id::new("queue row"), Sense::DRAG);
        self.drag_row(ui, &ground);
        self.ask_for_covers(ui);
        let (mut covers, mut songs, mut row) = (Vec::new(), Vec::new(), Vec::new());
        for away in self.stage.places() {
            let Some((index, id)) = self.stage.scene.as_ref().and_then(|scene| scene.span(away)).map(|span| (span.index, span.id)) else { continue };
            let is_current = away == 0;
            let song = self.current.as_ref().filter(|_| is_current).or_else(|| self.queue.get(index));
            let Some(song) = song.filter(|song| song.id == id).cloned() else { continue };
            let Some(on_axis) = self.stage.on_axis(away, id).filter(|(_, width)| *width >= SMALLEST) else { continue };
            let cover = relief::cover(scene, away as f32, self.stage.risen(away, id), Some(on_axis), rung.unwrap_or(Rung::Plain));
            let cover = if rung.is_some() { cover } else { cover.laid_flat() };
            // the current song and those beside it have a place here even if the row was moved away from them
            if !cover.bounds().intersects(ui.ctx().screen_rect()) {
                continue;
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
        self.touch_row(ui, &ground, row, &songs);
        covers
    }

    /// `covers`: the whole row, also between the covers.
    fn drag_row(&mut self, ui: &egui::Ui, covers: &Response) {
        let Some(scene) = self.stage.scene.take() else { return };
        self.turn_row(ui, covers, &scene);
        self.follow_pointer(ui, &scene.axis);
        self.stage.scene = Some(scene);
    }

    fn follow_pointer(&mut self, ui: &egui::Ui, axis: &Axis) {
        let slack = ui.ctx().options(|options| options.input_options.max_click_dist);
        let Some(press) = &mut self.stage.press else { return };
        let mut way = 0.0;
        ui.input(|input| {
            let latest = input.pointer.interact_pos().filter(|_| input.pointer.primary_down());
            for at in input.events.iter().map_while(before_release).flatten().chain(latest) {
                press.is_drag |= at.distance(press.at) > slack;
                if press.is_drag {
                    way += at.x - press.pointer;
                    press.pointer = at.x;
                }
            }
        });
        if way != 0.0 {
            self.stage.view.move_row(way, ui.input(|input| input.time), axis);
        }
    }

    /// Moves the row by a wheel that turns sideways over `resp`.
    pub(super) fn turn_row(&mut self, ui: &egui::Ui, resp: &Response, scene: &Scene) {
        let is_covered = ui.ctx().pointer_latest_pos().is_some_and(|at| self.stage.opening.covers(at));
        if !resp.contains_pointer() || is_covered {
            return;
        }
        let width = scene.now.width;
        let (way, clock) = ui.input(|input| (input.events.iter().map(|event| sideways(event, width)).sum::<f32>(), input.time));
        if way != 0.0 {
            self.stage.view.move_row(way, clock, &scene.axis);
            ui::repaint_in(ui.ctx(), Duration::ZERO);
        }
    }

    /// Before the view takes its step. A moved row stays while the mouse button is down on it or the pointer moves.
    pub(super) fn hold_row(&mut self, ctx: &egui::Context, axis: &Axis) {
        let (clock, moves) = ctx.input(|input| (input.time, input.pointer.delta() != Vec2::ZERO));
        let is_on_view = |at| ctx.layer_id_at(at).is_none_or(|layer| layer == LayerId::background());
        if self.queue_menu_holds_row(ctx) {
            self.stage.view.hold_row(clock, axis);
        }
        if moves && ctx.pointer_latest_pos().is_some_and(is_on_view) || self.stage.press.is_some() {
            self.stage.view.move_row(0.0, clock, axis);
        }
    }

    /// Covers for the songs in view first, then for those that a drag brings next.
    fn ask_for_covers(&mut self, ui: &egui::Ui) {
        let Some(scene) = &self.stage.scene else { return };
        let window = ui.ctx().screen_rect().x_range();
        let place = |span: &Span| scene.reach(&self.stage.view, span);
        let spans = scene.axis.spans.iter().enumerate().filter(|(place, _)| *place != scene.axis.current);
        let near = spans.filter(|(_, span)| place(span).max > window.min && place(span).min < window.max + window.span());
        let (seen, ahead): (Vec<_>, Vec<_>) = near.partition(|(_, span)| place(span).min < window.max);
        let room = MOST_COVERS.saturating_sub(seen.len());
        let songs = seen.into_iter().chain(ahead.into_iter().take(room)).filter_map(|(_, span)| self.queue.get(span.index));
        let missing = songs.filter(|song| self.loaded_cover(song).is_none()).filter_map(|song| song.cover_url(COVER_NOW));
        let urls: Vec<_> = missing.filter(|url| !self.requested.contains(url)).take(MOST_COVERS).collect();
        for url in urls {
            self.request_cover(&url);
        }
    }

    fn touch_row(&mut self, ui: &egui::Ui, ground: &Response, mut row: Vec<Shown>, songs: &[Track]) {
        let pointed = ui.input(|input| input.pointer.latest_pos()).and_then(|at| {
            let remover = target_at(&self.stage.row, at).filter(|target| target.removes);
            remover.or_else(|| target_at(&row, at))
        });
        // while the button is down, everything stays as it was pressed
        let pointed = self.stage.press.as_ref().map_or(pointed, |press| press.on.filter(|_| !press.is_drag));
        let pointed = pointed.and_then(|target| row.iter().position(|shown| shown.target == target.cover()));
        let mut places = Vec::new();
        // the last one lies on top
        for place in (0..row.len()).filter(|place| Some(*place) != pointed).chain(pointed) {
            let Shown { cover, target, .. } = row[place];
            let id = Id::new(("queue cover", target.id, target.index, target.entry));
            places.push((ui.interact(cover.body(), id, Sense::click()), target));
        }
        // Enter plays the one with the focus, wherever the pointer rests
        let focused = places.iter().find(|(resp, _)| resp.has_focus() && self.stage.press.is_none()).cloned();
        if let Some((place, (resp, target))) = pointed.zip(places.last().cloned()) {
            let remover = self.touch_pointed(ui, ground.rect, &mut row[place], &resp);
            places.extend(remover.map(|resp| (resp, Target { removes: true, ..target })));
            if resp.hovered() && focused.is_none() {
                resp.on_hover_text(self.song_hint(&songs[place], target.index));
            }
        }
        if let Some((resp, target)) = focused {
            let song = row.iter().position(|shown| shown.target == target).map(|place| &songs[place]);
            song.into_iter().for_each(|song| resp.show_tooltip_text(self.song_hint(song, target.index)));
        }
        self.keep_queue_menu(ui.ctx(), true);
        let last = std::mem::replace(&mut self.stage.row, row);
        self.take_right_click(ui, &last, &places, songs);
        self.take_press(ui, ground, &last, &places);
    }

    /// `ground`: where the row takes the mouse. Returns the button to remove the song, if it can be removed.
    fn touch_pointed(&self, ui: &egui::Ui, ground: Rect, shown: &mut Shown, resp: &Response) -> Option<Response> {
        let Target { index, is_current, .. } = shown.target;
        let is_pointed = self.stage.press.is_some() || ui::is_pointed_at(ui, resp.rect);
        // the queue never drops the song that it is at, which in a jam can be a later one than the one that is heard
        let remover = (is_pointed && !is_current && index != self.queue_index).then(|| {
            // elsewhere no click counts
            let rect = remover_on(&shown.cover, resp.rect.intersect(ground))?;
            shown.remover = Some(rect);
            Some(ui.interact(rect, resp.id.with("remove"), Sense::click()))
        });
        let remover = remover.flatten();
        remover.iter().chain([resp]).for_each(ui::pointer_on_hover);
        remover
    }

    fn song_hint(&self, song: &Track, index: usize) -> String {
        let mut text = format!("{} · {}", song.title, song.artist_name());
        if let Some(name) = self.jam_added_by(index) {
            text += &format!("\nadded by {name}");
        }
        text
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
    fn take_press(&mut self, ui: &egui::Ui, ground: &Response, last: &[Shown], places: &[(Response, Target)]) {
        if let Some(at) = ui.input(|input| input.events.iter().rev().find_map(pressed_at)) {
            let mut row = places.iter().map(|(resp, _)| resp).chain([ground]);
            // with another button down, egui stays with the place where that one was pressed
            let is_on_row = ground.rect.contains(at) && row.any(|resp| resp.is_pointer_button_down_on() || resp.clicked());
            let songs = if self.in_jam() { Vec::new() } else { self.queue.iter().map(|song| song.id).collect() };
            self.stage.press = is_on_row.then(|| Press { at, pointer: at.x, is_drag: false, on: target_at(last, at), songs });
        }
        self.forget_removal(ui);
        let Some((resp, target)) = places.iter().find(|(resp, _)| resp.clicked()) else { return };
        let target = if resp.clicked_by(PointerButton::Primary) {
            let Some(Press { at, on, songs, is_drag: false, .. }) = self.stage.press.take() else { return };
            let time = ui.input(|input| input.time);
            if self.is_double_click(ui, at, time) {
                self.stage.started = Some((at, time));
                return;
            }
            // songs may have been added at the end
            let is_same_queue = songs.len() <= self.queue.len() && songs.iter().zip(&self.queue).all(|(id, song)| *id == song.id);
            let on = on.filter(|on| is_same_queue && places.iter().any(|(_, target)| target == on));
            let on = on.filter(|on| on.removes || self.stage.removed_at.is_none());
            self.stage.started = on.filter(|on| !on.removes && !on.is_current).map(|_| (at, time));
            if on.is_some_and(|on| on.removes) {
                self.stage.removed_at = Some(at);
            }
            on
        } else {
            Some(*target)
        };
        self.wants.extend(target.and_then(|target| self.want_of(target)));
    }

    /// A long touch counts too. `last` as for [`Self::take_press`], and `songs` are those of the row now.
    fn take_right_click(&mut self, ui: &egui::Ui, last: &[Shown], places: &[(Response, Target)], songs: &[Track]) {
        let pressed_at = |event: &Event| if let Event::PointerButton { pos, pressed: true, .. } = event { Some(*pos) } else { None };
        if let Some(at) = ui.input(|input| input.events.iter().rev().find_map(pressed_at)) {
            self.stage.menu_on = target_at(last, at).map(Target::cover);
        }
        if !places.iter().any(|(resp, _)| resp.secondary_clicked()) || self.stage.press.as_ref().is_some_and(|press| press.is_drag) {
            return;
        }
        self.stage.press = None;
        let is_it = |target: &Target| self.stage.menu_on.is_some_and(|on| (on.index, on.id, on.entry) == (target.index, target.id, target.entry));
        let Some(place) = self.stage.row.iter().position(|shown| is_it(&shown.target)) else { return };
        let target = self.stage.row[place].target;
        let Some((resp, _)) = places.iter().find(|(_, other)| *other == target) else { return };
        self.open_queue_menu(resp.clone(), songs[place].clone(), (!target.is_current).then_some(target.index), true);
    }

    /// Whether a click started a song just before, there. By now another song may have come to lie under it.
    pub(super) fn is_double_click(&self, ui: &egui::Ui, at: Pos2, time: f64) -> bool {
        let slack = ui.ctx().options(|options| options.input_options.max_click_dist);
        self.stage.started.is_some_and(|(place, then)| time - then < DOUBLE_CLICK && at.distance(place) <= slack)
    }

    /// The covers close up after a removal, so the next click there is not meant for what lies there then.
    fn forget_removal(&mut self, ui: &egui::Ui) {
        let Some(place) = self.stage.removed_at else { return };
        let slack = ui.ctx().options(|options| options.input_options.max_click_dist);
        let is_gone = ui.input(|input| {
            let moved = input.events.iter().any(|event| match event {
                Event::PointerMoved(at) | Event::PointerButton { pos: at, .. } => at.distance(place) > slack,
                Event::PointerGone => true,
                _ => false,
            });
            moved || input.pointer.latest_pos().is_none_or(|at| at.distance(place) > slack)
        });
        if is_gone {
            self.stage.removed_at = None;
        }
    }

    /// What a click on the queue's button or its entry in a menu asks for.
    pub(super) fn queue_want(&self, resp: &Response) -> Want {
        // Tab reaches every song in the drawer, on the level only those in view
        let by_keyboard = !resp.clicked_by(PointerButton::Primary);
        if by_keyboard && self.has_queue_level() { Want::Open(Drawer::Queue) } else { Want::Queue }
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
    pub(in crate::app) fn has_song(&self, index: usize, id: u64) -> bool {
        self.queue.get(index).is_some_and(|song| song.id == id)
    }

    /// Removes everything after the current song.
    pub(in crate::app) fn clear_queue(&mut self) {
        if self.queue_remove_many(&self.upcoming()) {
            self.toast_with_undo("Queue cleared");
        }
    }

    /// Whether the queue level stands in for a queue that the main view leaves out.
    pub(super) fn has_queue_level(&self) -> bool {
        self.rects.missing.queue && self.rects.missing.queue_has_level && self.current.is_some()
    }

    pub(super) fn is_on_queue_level(&self) -> bool {
        self.stage.scene.as_ref().is_some_and(|scene| self.stage.view.level(scene.zooms) == Level::Queue)
    }

    pub(super) fn toggle_queue_level(&mut self) {
        let queue = Wish::Level(Level::Queue);
        if !self.shows_detail() {
            (self.now_open, self.stage.opens_on, self.stage.before_queue) = (true, Some(queue), None);
        } else if self.is_on_queue_level() {
            let before = self.stage.before_queue.take().unwrap_or_default();
            self.stage.view.wish(before);
        } else {
            self.stage.before_queue = Some(self.stage.view.wished());
            self.stage.view.wish(queue);
        }
        if let Some(ctx) = &self.egui_ctx {
            ui::repaint_in(ctx, Duration::ZERO);
        }
    }

    /// `area` is that of the timeline.
    pub(super) fn queue_texts(&mut self, ui: &mut egui::Ui, area: Rect) {
        let Some(scene) = &self.stage.scene else { return };
        let far = scene.far(&self.stage.view);
        if far <= TOUCHABLE_FAR {
            return;
        }
        let has_more = self.place() + 1 < self.queue.len();
        let has_list = self.queue_is_in_drawer() && !self.queue.is_empty();
        let font = FontId::new(TEXT, FontFamily::Proportional);
        let [list, clear, note] = ["List", "Clear", NOTHING_LEFT].map(|text| lay_out(ui.painter(), text, font.clone()));
        let right = area.right() - scene.now.margins[1];
        // above the time at the playhead, which can come this far
        let half = (ui.ctx().screen_rect().height() * HALF.end()).min(area.height() / 2.0);
        let bottom = (area.center().y - half - BESIDE_PLAYHEAD - TIME).max(area.top() - REACH + clear.size().y);
        // in a low window that is in the middle of the covers, which would lose their clicks there
        let middle = self.stage.row.first().map(|shown| shown.cover.center.y).filter(|_| scene.has_relief);
        let is_on_covers = middle.is_some_and(|middle| bottom - clear.size().y < middle + 2.0 * AROUND_TEXT.y);
        let above = self.stage.relief.filter(|_| is_on_covers);
        let bottom = above.map_or(bottom, |relief| relief.min + AROUND_TEXT.y + clear.size().y);
        let ui = &mut ui.new_child(UiBuilder::new());
        if let Some(relief) = above {
            ui.set_clip_rect(ui.clip_rect().union(Rect::from_x_y_ranges(ui.clip_rect().x_range(), relief)));
        }
        let before = |right: f32, size: Vec2| Align2::RIGHT_BOTTOM.anchor_size(pos2(right, bottom), size);
        let behind = pos2(self.end_of_row(scene) + BESIDE_PLAYHEAD, area.center().y - note.size().y / 2.0);
        let is_behind = !has_more && behind.x + note.size().x <= right;
        let shade = if scene.has_relief { far } else { 0.0 };

        let mut end = right;
        if has_more {
            let place = before(end, clear.size());
            end = place.left() - TEXT_GAP;
            if text_button(ui, "clear the queue", place, clear, far, shade).clicked() {
                self.wants.push(Want::ClearQueue);
            }
        }
        if has_list {
            let place = before(end, list.size());
            end = place.left() - TEXT_GAP;
            let resp = text_button(ui, "list the queue", place, list, far, shade);
            if resp.clicked() {
                self.wants.push(Want::Open(Drawer::Queue));
                self.drawer_button = Some(resp.rect);
            }
        }
        if !has_more {
            let place = if is_behind { Rect::from_min_size(behind, note.size()) } else { before(end, note.size()) };
            if !is_behind {
                end = place.left() - TEXT_GAP;
            }
            let inks = Inks::new();
            paint_text(ui, place, note, inks.text.gamma_multiply(0.75 * far), if is_behind { 0.0 } else { shade });
        }
        let left = area.left() + scene.now.margins[0];
        let room = end - left;
        if let Some(list) = self.playing_list().filter(|_| room >= LEAST_ROOM) {
            let mut job = LayoutJob::simple(format!("{PLAYING_FROM} {}", list.title), font, Color32::PLACEHOLDER, room);
            job.wrap = TextWrapping::truncate_at_width(room);
            let text = ui.painter().layout_job(job);
            let place = Align2::LEFT_BOTTOM.anchor_size(pos2(left, bottom), text.size());
            if text_button(ui, "go to the list", place, text, far, shade).clicked() {
                self.wants.push(Want::ToPlaying);
            }
        }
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

/// `far` and `shade`: how much there is of the text, and of what lies between it and the covers.
fn text_button(ui: &egui::Ui, id: &str, place: Rect, text: Arc<Galley>, far: f32, shade: f32) -> Response {
    let resp = ui.interact(place.expand2(AROUND_TEXT), Id::new(id), Sense::click());
    ui::pointer_on_hover(&resp);
    let strength = if resp.hovered() || resp.has_focus() { 1.0 } else { 0.75 };
    paint_text(ui, place, text, Inks::new().text.gamma_multiply(strength * far), shade);
    resp
}

fn paint_text(ui: &egui::Ui, place: Rect, text: Arc<Galley>, ink: Color32, shade: f32) {
    if shade > 0.0 {
        ui.painter().rect_filled(place.expand2(vec2(6.0, 2.0)), 5.0, Inks::new().shade.gamma_multiply(shade));
    }
    ui.painter().galley_with_override_text_color(place.min, text, ink);
}

#[cfg(test)]
pub(super) mod tests {
    use eframe::egui::{pos2, vec2, Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, Shape, Vec2};

    use super::super::detail::tests::{detailed, load};
    use super::super::drawer::Drawer;
    use super::super::tests::{flood, glass, place, WINDOW};
    use super::super::timeline::tests::VIEW;
    use super::super::Want;
    use crate::app::jam::tests::in_jam;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::jam::room::Op;
    use crate::relief_gl::State;
    use crate::theme::read::read;
    use crate::timeline::{Level, Wish};
    use crate::ui::icons;

    const NOTHING_LEFT: &str = "No more tracks in the queue.";

    pub(in super::super) fn frames(test: &mut TestApp, count: usize) -> Drawn {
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
    pub(in super::super) fn queue_of(ids: &[u64]) -> TestApp {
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

    pub(in super::super) fn jamming() -> (TestApp, impl FnMut() -> Vec<Op>) {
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

    pub(in super::super) fn queue(test: &TestApp) -> Vec<u64> {
        test.app.queue.iter().map(|song| song.id).collect()
    }

    /// The index of the current song, its id, and whether it plays.
    pub(in super::super) fn plays(test: &TestApp) -> (usize, u64, bool) {
        (test.app.queue_index, test.app.current.as_ref().unwrap().id, test.app.playing)
    }

    /// The covers from left to right.
    fn bodies(test: &TestApp) -> Vec<(u64, Rect)> {
        let mut covers: Vec<_> = test.app.stage.drawn.iter().map(|(id, cover)| (*id, cover.body())).collect();
        covers.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
        covers
    }

    /// The middle of the cover that is so many places from the left.
    pub(in super::super) fn on_cover(test: &TestApp, place: usize) -> Pos2 {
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

    pub(in super::super) fn button(pos: Pos2, pressed: bool) -> Vec<Event> {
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
    pub(in super::super) fn is_removed(test: &mut TestApp, entry: u32) {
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
        test.frame(button(pos2(cover.x, 5.0), false));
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

    /// Presses there and goes there, without letting go.
    pub(in super::super) fn drag(test: &mut TestApp, from: Pos2, way: f32) -> Pos2 {
        test.frame(button(from, true));
        for part in [0.5, 1.0] {
            test.frame(vec![Event::PointerMoved(from + vec2(part * way, 0.0))]);
        }
        from + vec2(way, 0.0)
    }

    fn drag_cover(test: &mut TestApp, place: usize, way: f32) -> Pos2 {
        let from = on_cover(test, place);
        drag(test, from, way)
    }

    pub(in super::super) fn many(count: u64) -> TestApp {
        queue_of(&(1..=count).collect::<Vec<_>>())
    }

    /// The left edge of the cover of this song, if it is in view.
    pub(in super::super) fn left_of(test: &TestApp, id: u64) -> Option<f32> {
        bodies(test).iter().find(|(own, _)| *own == id).map(|(_, body)| body.left())
    }

    pub(in super::super) fn scroll(at: Pos2, delta: Vec2, modifiers: Modifiers) -> Vec<Event> {
        vec![Event::PointerMoved(at), Event::MouseWheel { unit: MouseWheelUnit::Point, delta, modifiers }]
    }

    #[test]
    fn dragging_the_covers_reaches_the_150th_song() {
        let mut test = many(200);
        for _ in 0..60 {
            let end = drag(&mut test, pos2(1300.0, 400.0), -1200.0);
            test.frame(button(end, false));
        }
        // the second song is the current one, and the last one of the row stands at its left end
        let seen = bodies(&test);
        assert!(seen.iter().all(|(id, _)| (150..=152).contains(id)) && seen.last().unwrap().0 == 152, "{seen:?}");
        assert!(seen.last().unwrap().1.left() < 200.0, "{seen:?}");
        assert_eq!((plays(&test), queue(&test).len()), ((1, 2, true), 200));
        for _ in 0..60 {
            let end = drag(&mut test, pos2(100.0, 400.0), 1200.0);
            test.frame(button(end, false));
        }
        assert_eq!(bodies(&test)[0].0, 1);
    }

    #[test]
    fn a_drag_moves_the_row_with_the_pointer_and_is_no_click() {
        let mut test = many(20);
        for (from, on_button) in [(on_cover(&test, 4), false), (remover(&mut test, 4), true), (pos2(700.0, 130.0), false)] {
            let before = left_of(&test, 5).unwrap();
            let end = drag(&mut test, from, -90.0);
            assert!((left_of(&test, 5).unwrap() - before + 90.0).abs() < 12.0, "on a button: {on_button}");
            // back to where it was pressed: still no click
            test.frame(vec![Event::PointerMoved(from)]);
            assert!((left_of(&test, 5).unwrap() - before).abs() < 1.0);
            test.frame(button(from, false));
            frames(&mut test, 2);
            assert_eq!((queue(&test).len(), plays(&test)), (20, (1, 2, true)), "{end}");
        }
    }

    #[test]
    fn a_drag_does_not_begin_before_the_pointer_has_gone_a_way() {
        let mut test = many(20);
        let (from, before) = (on_cover(&test, 4), left_of(&test, 5));
        test.frame(button(from, true));
        test.frame(vec![Event::PointerMoved(from + vec2(4.0, 0.0))]);
        assert!((left_of(&test, 5).unwrap() - before.unwrap()).abs() < 1.0);
        test.frame(button(from + vec2(4.0, 0.0), false));
        assert_eq!(plays(&test), (4, 5, true));
    }

    /// egui forgets how far the pointer went when another button goes down.
    #[test]
    fn a_way_there_and_back_is_a_drag_whatever_else_is_pressed() {
        for in_one_frame in [false, true] {
            let mut test = many(20);
            let from = on_cover(&test, 4);
            let other = |pressed| Event::PointerButton { pos: from, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
            test.frame(button(from, true));
            let events = vec![Event::PointerMoved(from + vec2(90.0, 0.0)), Event::PointerMoved(from), other(true)];
            if in_one_frame {
                test.frame(events);
            } else {
                events.into_iter().for_each(|event| drop(test.frame(vec![event])));
            }
            test.frame(button(from, false));
            test.frame(vec![other(false)]);
            assert_eq!(plays(&test), (1, 2, true), "in one frame: {in_one_frame}");
        }
    }

    #[test]
    fn escape_ends_a_drag_and_not_the_view() {
        use eframe::egui::Key;
        let mut test = many(20);
        let from = on_cover(&test, 4);
        let end = drag(&mut test, from, -90.0);
        let held = left_of(&test, 5).unwrap();
        test.frame(vec![Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        test.frame(vec![Event::PointerMoved(end - vec2(90.0, 0.0))]);
        assert!(test.app.now_open && (left_of(&test, 5).unwrap() - held).abs() < 1.0);
        test.frame(button(end, false));
        assert_eq!(plays(&test), (1, 2, true));
    }

    #[test]
    fn a_press_beside_the_row_does_not_drag_it() {
        let mut test = many(20);
        let area = test.app.stage.scene.as_ref().unwrap().area;
        let before = left_of(&test, 5).unwrap();
        let other = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
        // egui stays with the row, where the other button went down
        test.frame(vec![Event::PointerMoved(pos2(700.0, 400.0))]);
        test.frame(vec![other(pos2(700.0, 400.0), true)]);
        drag(&mut test, pos2(700.0, area.bottom() + 20.0), -90.0);
        assert!((left_of(&test, 5).unwrap() - before).abs() < 1.0);
    }

    #[test]
    fn a_drag_on_a_drawer_does_not_move_the_row_below() {
        let mut test = many(20);
        test.app.open_drawer(Drawer::Text);
        assert!(frames(&mut test, 200).contains("Lyrics"));
        let before = left_of(&test, 5).unwrap();
        drag(&mut test, pos2(1300.0, 400.0), -200.0);
        assert!((left_of(&test, 5).unwrap() - before).abs() < 1.0);
    }

    #[test]
    fn a_drag_on_the_waveform_seeks_and_does_not_move_the_row() {
        let mut test = many(20);
        test.app.loading = None;
        let scene = test.app.stage.scene.as_ref().unwrap();
        let from = pos2(scene.reach(&test.app.stage.view, &scene.axis.spans[1]).min + 30.0, scene.area.center().y);
        let before = left_of(&test, 5).unwrap();
        drag(&mut test, from, 60.0);
        assert!(test.app.scrubbing);
        assert!((left_of(&test, 5).unwrap() - before).abs() < 1.0);
    }

    #[test]
    fn the_row_glides_back_after_four_seconds() {
        let mut test = many(20);
        let before = left_of(&test, 5).unwrap();
        let end = drag_cover(&mut test, 4, -300.0);
        test.frame(button(end, false));
        let held = left_of(&test, 5).unwrap();
        frames(&mut test, 220);
        assert!((left_of(&test, 5).unwrap() - held).abs() < 1.0);
        for turn in 0..300 {
            test.frame(vec![Event::PointerMoved(pos2(700.0 + (turn % 2) as f32, 400.0))]);
        }
        assert!((left_of(&test, 5).unwrap() - held).abs() < 1.0, "the pointer moves over it");
        frames(&mut test, 230);
        assert!((left_of(&test, 5).unwrap() - held).abs() < 1.0);
        frames(&mut test, 20);
        let there = left_of(&test, 5).unwrap();
        assert!(there > held + 5.0 && there < before - 5.0, "it glides: {held}, {there}, {before}");
        frames(&mut test, 300);
        assert!((left_of(&test, 5).unwrap() - before).abs() < 1.0);
    }

    #[test]
    fn a_pointer_over_a_drawer_does_not_hold_the_row() {
        let mut test = many(20);
        let before = left_of(&test, 5).unwrap();
        let end = drag_cover(&mut test, 4, -300.0);
        test.frame(button(end, false));
        test.app.open_drawer(Drawer::Text);
        for turn in 0..600 {
            test.frame(vec![Event::PointerMoved(pos2(1300.0 + (turn % 2) as f32, 400.0))]);
        }
        assert!((left_of(&test, 5).unwrap() - before).abs() < 1.0);
    }

    #[test]
    fn a_row_that_is_held_does_not_glide_back() {
        let mut test = many(20);
        drag_cover(&mut test, 4, -300.0);
        let held = left_of(&test, 5).unwrap();
        frames(&mut test, 400);
        // the window was not drawn for a while
        test.step = 6.0;
        test.frame(vec![]);
        assert!((left_of(&test, 5).unwrap() - held).abs() < 1.0);
    }

    /// Nothing else wakes the window at rest.
    #[test]
    fn the_window_wakes_when_the_row_has_to_glide_back() {
        let mut test = many(20);
        test.app.playing = false;
        test.app.finished = true;
        // the app draws twice a second anyway
        let still = frames(&mut test, 400).repaint;
        let end = drag_cover(&mut test, 4, -300.0);
        test.frame(button(end, false));
        test.frame(vec![Event::PointerGone]);
        assert_eq!(frames(&mut test, 60).repaint, still, "it rests");
        let wakes = frames(&mut test, 165).repaint.as_secs_f64();
        assert!(wakes > 0.1 && wakes < 0.3, "{wakes}");
        assert_eq!(frames(&mut test, 900).repaint, still);
    }

    #[test]
    fn a_wheel_that_turns_sideways_moves_the_row() {
        let shift = Modifiers::SHIFT;
        let mut test = many(20);
        let timeline = test.app.stage.scene.as_ref().unwrap().area.center();
        for (at, delta, modifiers, way) in [
            (pos2(700.0, 400.0), vec2(-90.0, 10.0), Modifiers::NONE, -90.0),
            (timeline, vec2(-90.0, 0.0), Modifiers::NONE, -90.0),
            (pos2(700.0, 400.0), vec2(0.0, 90.0), shift, 90.0),
            (timeline, vec2(0.0, 90.0), shift, 90.0),
            (pos2(700.0, 400.0), vec2(-10.0, -90.0), Modifiers::NONE, 0.0),
            (pos2(700.0, 400.0), vec2(-90.0, 0.0), Modifiers::CTRL, 0.0),
        ] {
            let before = left_of(&test, 5).unwrap();
            test.frame(scroll(at, delta, modifiers));
            frames(&mut test, 3);
            let moved = left_of(&test, 5).unwrap() - before;
            assert!((moved - way).abs() < 12.0 && (way != 0.0 || moved.abs() < 1.0), "{delta} at {at}: {moved}");
        }
        assert_eq!(test.app.stage.view.level(test.app.stage.scene.as_ref().unwrap().zooms), Level::Queue);
    }

    #[test]
    fn the_row_stays_when_radio_appends_songs_and_when_the_song_changes() {
        use super::super::detail::tests::play;
        let mut test = many(20);
        let end = drag_cover(&mut test, 4, -300.0);
        test.frame(button(end, false));
        let held = left_of(&test, 6).unwrap();
        test.app.queue.extend((30..40).map(song));
        frames(&mut test, 5);
        assert!((left_of(&test, 6).unwrap() - held).abs() < 1.0);
        play(&mut test, 3);
        frames(&mut test, 60);
        assert!((left_of(&test, 6).unwrap() - held).abs() < 12.0, "{held}, {:?}", left_of(&test, 6));
    }

    #[test]
    fn only_covers_in_view_are_asked_for() {
        // the large ones are there for the change of songs
        let asked = |test: &TestApp| test.app.requested.iter().filter(|url| url.contains("320x320")).count();
        let mut test = many(200);
        // so short that many more than twelve are in view after a drag
        test.app.queue.iter_mut().skip(20).for_each(|song| song.duration = 40);
        frames(&mut test, 200);
        test.app.textures.clear();
        test.app.requested.clear();
        test.frame(vec![]);
        let (seen, first) = (bodies(&test).len(), asked(&test));
        assert!(first > seen + 1 && first <= 13, "{first} for {seen} in view");
        frames(&mut test, 30);
        assert_eq!(asked(&test), first, "nothing more at rest");

        let mut before = first;
        for _ in 0..4 {
            let from = pos2(1300.0, 400.0);
            let to = from - vec2(1200.0, 0.0);
            for events in [button(from, true), vec![Event::PointerMoved(to)], button(to, false)] {
                test.frame(events);
                assert!(asked(&test) <= before + 13, "{} after {before}", asked(&test));
                before = asked(&test);
            }
        }
        frames(&mut test, 10);
        let in_view = bodies(&test);
        assert!(in_view.len() > 13, "{}", in_view.len());
        for (id, _) in in_view {
            let url = song(id).cover_url(crate::app::COVER_NOW).unwrap();
            assert!(test.app.requested.contains(&url), "{id} is in view");
        }
    }

    #[test]
    fn a_queue_of_150_songs_costs_no_more_than_nine() {
        let (mut nine, mut many) = (many(10), many(200));
        let few = nine.frame(vec![]).shapes.len();
        assert!(many.frame(vec![]).shapes.len() <= few + 2);
        assert!(many.app.stage.drawn.len() <= nine.app.stage.drawn.len() + 1);
    }

    #[test]
    fn covers_out_of_view_take_no_clicks() {
        let mut test = many(200);
        let widgets = |test: &TestApp| test.app.stage.row.len();
        assert!(widgets(&test) < 12, "{}", widgets(&test));
        assert!(bodies(&test).iter().all(|(_, body)| body.right() > 0.0 && body.left() < 1440.0));
        let end = drag(&mut test, pos2(1300.0, 400.0), -1200.0);
        test.frame(button(end, false));
        assert!(widgets(&test) < 14 && left_of(&test, 2).is_none());
    }

    pub(in super::super) fn in_flood() -> TestApp {
        let mut test = flood(WINDOW);
        test.step = 1.0 / 60.0;
        test
    }

    pub(in super::super) fn rest(test: &mut TestApp) -> Drawn {
        frames(test, 400)
    }

    pub(in super::super) fn press_queue(test: &mut TestApp) {
        let at = *rest(test).texts(icons::QUEUE).last().unwrap();
        test.click(at.center());
        rest(test);
    }

    /// The level of the detail view, if it is open.
    pub(in super::super) fn level(test: &TestApp) -> Option<Level> {
        let scene = test.app.stage.scene.as_ref().filter(|_| test.app.now_open)?;
        Some(test.app.stage.view.level(scene.zooms))
    }

    fn pick_level(test: &mut TestApp, name: &str) {
        let levels = place(test, "levels");
        let at = rest(test).texts(name).into_iter().find(|at| levels.contains(at.center())).unwrap();
        test.click(at.center());
        rest(test);
    }

    #[test]
    fn the_queue_button_opens_the_queue_level_in_flood() {
        let mut test = in_flood();
        press_queue(&mut test);
        assert_eq!((level(&test), test.app.drawer), (Some(Level::Queue), None));
        assert!(rest(&mut test).contains("Clear"));

        // that was for this time only
        test.app.now_open = false;
        rest(&mut test);
        test.app.now_open = true;
        rest(&mut test);
        assert_eq!(level(&test), Some(Level::Song));
    }

    #[test]
    fn a_view_that_never_came_leaves_no_wish_behind() {
        let mut test = in_flood();
        test.app.carry_out(Want::Queue);
        test.app.now_open = false;
        rest(&mut test);
        test.app.now_open = true;
        rest(&mut test);
        assert_eq!(level(&test), Some(Level::Song));
    }

    #[test]
    fn pressed_again_it_goes_back_to_the_level_before() {
        let wish = |test: &TestApp| test.app.stage.view.wished();
        let open = || {
            let mut test = in_flood();
            test.app.now_open = true;
            rest(&mut test);
            test
        };
        let mut test = open();
        pick_level(&mut test, "Song");
        press_queue(&mut test);
        assert_eq!(level(&test), Some(Level::Queue));
        press_queue(&mut test);
        assert_eq!(wish(&test), Wish::Level(Level::Song));

        let mut test = open();
        press_queue(&mut test);
        press_queue(&mut test);
        assert_eq!(wish(&test), Wish::Auto);

        let mut test = in_flood();
        press_queue(&mut test);
        press_queue(&mut test);
        assert_eq!((wish(&test), test.app.now_open), (Wish::Auto, true));

        // what was before is over once a level was picked
        let mut test = open();
        pick_level(&mut test, "Song");
        press_queue(&mut test);
        pick_level(&mut test, "Song");
        pick_level(&mut test, "Queue");
        press_queue(&mut test);
        assert_eq!(wish(&test), Wish::Auto);

        let mut test = open();
        pick_level(&mut test, "Song");
        press_queue(&mut test);
        let over = place(&test, "timeline").center();
        test.frame(vec![Event::PointerMoved(over)]);
        for notches in [1.0, -30.0] {
            test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Line, delta: vec2(0.0, notches), modifiers: Modifiers::NONE }]);
            rest(&mut test);
        }
        assert_eq!(level(&test), Some(Level::Queue));
        press_queue(&mut test);
        assert_eq!(wish(&test), Wish::Auto);

        // nor does it outlast the view
        let mut test = open();
        pick_level(&mut test, "Song");
        press_queue(&mut test);
        test.app.now_open = false;
        press_queue(&mut test);
        assert_eq!(level(&test), Some(Level::Queue));
        press_queue(&mut test);
        assert_eq!(wish(&test), Wish::Auto);
    }

    #[test]
    fn the_queue_button_is_lit_on_the_queue_level() {
        let is_lit = |drawn: &Drawn| {
            let icon = drawn.texts(icons::QUEUE).last().unwrap().center();
            let is_line = |rect: Rect| rect.size() == vec2(12.0, 2.0) && rect.center().distance(icon) < 20.0;
            drawn.shapes.iter().any(|clipped| matches!(&clipped.shape, Shape::Rect(shape) if is_line(shape.rect)))
        };
        let mut test = in_flood();
        assert!(!is_lit(&rest(&mut test)));
        test.app.now_open = true;
        assert!(!is_lit(&rest(&mut test)));
        press_queue(&mut test);
        assert!(is_lit(&rest(&mut test)));
        test.app.now_open = false;
        assert!(!is_lit(&rest(&mut test)));
    }

    const DESIGNS: [&str; 3] = ["glass", "flood", "board"];

    fn started(design: &str, window: Vec2, now_open: bool) -> TestApp {
        let mut test = if design == "flood" { flood(window) } else { TestApp::new(window) };
        if design == "board" {
            test.pick(read(include_str!("../../../examples/themes/board.toml")).unwrap());
        }
        test.step = 1.0 / 60.0;
        test.app.stage.painter.set_state(State::Works);
        test.frame(vec![]);
        test.wait_for_fonts();
        test.app.now_open = now_open;
        rest(&mut test);
        test
    }

    fn tap_q(test: &mut TestApp) {
        let key = |pressed| Event::Key { key: eframe::egui::Key::Q, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        test.frame(vec![key(true), key(false)]);
        rest(test);
    }

    /// The panel, the drawer and the level of the covers.
    fn queue_shown(test: &TestApp) -> (bool, Option<Drawer>, bool) {
        (test.app.queue_open, test.app.drawer, test.app.now_open && test.app.is_on_queue_level())
    }

    const NO_QUEUE: (bool, Option<Drawer>, bool) = (false, None, false);

    #[test]
    fn q_opens_the_queue_and_closes_it() {
        for design in DESIGNS {
            for window in [WINDOW, vec2(760.0, 440.0)] {
                for now_open in [false, true] {
                    let what = format!("{design}, {window}, full-screen: {now_open}");
                    let mut like_the_button = started(design, window, now_open);
                    like_the_button.app.carry_out(Want::Queue);
                    rest(&mut like_the_button);

                    let mut test = started(design, window, now_open);
                    assert_eq!(queue_shown(&test), NO_QUEUE, "{what}");
                    tap_q(&mut test);
                    assert_eq!(queue_shown(&test), queue_shown(&like_the_button), "{what}");
                    assert_ne!(queue_shown(&test), NO_QUEUE, "{what}");
                    tap_q(&mut test);
                    assert_eq!(queue_shown(&test), NO_QUEUE, "{what}, again");
                }
            }
        }
    }

    /// Also if the queue is open beneath that drawer, where it is not seen.
    #[test]
    fn q_puts_the_queue_in_place_of_another_drawer() {
        for design in DESIGNS {
            for window in [WINDOW, vec2(760.0, 440.0)] {
                for now_open in [false, true] {
                    let mut opened = started(design, window, now_open);
                    tap_q(&mut opened);
                    let opened = queue_shown(&opened);
                    for other in [Drawer::Text, Drawer::Credits, Drawer::Jam] {
                        for was_open in [false, true] {
                            let what = format!("{design}, {window}, full-screen: {now_open}, {other:?}, was open: {was_open}");
                            let mut test = started(design, window, now_open);
                            if was_open {
                                tap_q(&mut test);
                            }
                            test.app.open_drawer(other);
                            rest(&mut test);
                            assert_eq!(test.app.drawer, Some(other), "{what}");
                            tap_q(&mut test);
                            assert_eq!((queue_shown(&test), test.app.jam_tab), (opened, false), "{what}");
                            tap_q(&mut test);
                            assert_eq!(queue_shown(&test), NO_QUEUE, "{what}, again");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn without_a_song_it_opens_the_drawer() {
        let mut test = in_flood();
        test.app.current = None;
        test.app.carry_out(Want::Queue);
        assert_eq!((test.app.drawer, test.app.now_open), (Some(Drawer::Queue), false));
    }

    #[test]
    fn glass_and_board_keep_their_queue_panel() {
        let board = include_str!("../../../examples/themes/board.toml");
        for theme in [None, Some(board)] {
            let mut test = glass();
            if let Some(text) = theme {
                test.pick(read(text).unwrap());
            }
            frames(&mut test, 5);
            for is_open in [true, false] {
                test.app.carry_out(Want::Queue);
                assert_eq!((test.app.queue_open, test.app.drawer, test.app.now_open), (is_open, None, false));
            }
        }
    }

    #[test]
    fn a_theme_without_a_row_of_covers_keeps_the_drawer() {
        let without_relief = VIEW.replace("relief", "cover");
        let two = |cover: &str| format!("columns = [\"1fr\"]\nrows = [\"1fr\", \"60\"]\nlayout = \"\"\"\n{cover}\ncontrols\n\"\"\"");
        for detail in [two("cover"), two("relief"), without_relief] {
            let main = "columns = [\"1fr\"]\nrows = [\"1fr\", \"88\", \"44\"]\nlayout = \"\"\"\ncontent\ncontrols\nsettings\n\"\"\"";
            let text = format!("format = 2\nname = \"Test\"\n[main]\n{main}\n[detail]\n{detail}");
            let mut test = TestApp::new(WINDOW);
            test.pick(read(&text).unwrap_or_else(|problem| panic!("{problem}")));
            frames(&mut test, 5);
            assert!(test.app.current.is_some());
            for now_open in [false, true] {
                (test.app.now_open, test.app.drawer) = (now_open, None);
                frames(&mut test, 5);
                test.app.carry_out(Want::Queue);
                assert_eq!((test.app.drawer, test.app.now_open), (Some(Drawer::Queue), now_open));
            }
        }
    }

    #[test]
    fn a_theme_with_a_queue_of_its_own_opens_that() {
        let main = "columns = [\"1fr\", \"auto\"]\nrows = [\"1fr\", \"88\", \"44\"]\nlayout = \"\"\"\ncontent queue\ncontrols controls\nsettings settings\n\"\"\"";
        let mut test = TestApp::new(WINDOW);
        test.pick(read(&format!("format = 2\nname = \"Test\"\n[main]\n{main}\n[detail]\n{VIEW}")).unwrap_or_else(|problem| panic!("{problem}")));
        frames(&mut test, 5);
        assert!(test.app.current.is_some());
        test.app.carry_out(Want::Queue);
        assert_eq!((test.app.queue_open, test.app.drawer, test.app.now_open), (true, None, false));
    }

    #[test]
    fn the_jam_still_opens_in_the_drawer() {
        let mut test = in_flood();
        test.app.join_silent_jam();
        rest(&mut test);
        test.app.open_jam();
        assert_eq!((test.app.drawer, test.app.now_open), (Some(Drawer::Jam), false));
    }

    /// The drawer has all of the queue in reach of the Tab key, the level only what is in view.
    #[test]
    fn the_keyboard_opens_the_queue_in_the_drawer() {
        use eframe::egui::Key;
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        for (is_flood, now_open) in [(true, false), (true, true), (false, false)] {
            let mut test = if is_flood { in_flood() } else { glass() };
            test.app.now_open = now_open;
            let button =rest(&mut test).texts(icons::QUEUE).last().unwrap().center();
            let is_on_it = |test: &TestApp| {
                let focus = test.ctx.memory(|memory| memory.focused());
                focus.and_then(|id| test.ctx.read_response(id)).is_some_and(|resp| resp.rect.contains(button) && resp.rect.width() < 60.0)
            };
            let found = (0..200).any(|_| {
                test.frame(vec![key(Key::Tab)]);
                test.frame(vec![]);
                is_on_it(&test)
            });
            assert!(found, "Tab does not reach the button");
            test.frame(vec![key(Key::Enter)]);
            frames(&mut test, 5);
            assert_eq!((test.app.drawer, test.app.now_open), (is_flood.then_some(Drawer::Queue), now_open));
            assert_ne!(test.app.queue_open, is_flood);
        }
    }

    const WITHOUT_QUEUE: &str = "columns = [\"1fr\"]\nrows = [\"1fr\", \"88\", \"44\"]\nlayout = \"\"\"\ncontent\ncontrols\nsettings\n\"\"\"";
    const WINDOWS: [Vec2; 5] = [WINDOW, vec2(960.0, 600.0), vec2(900.0, 600.0), vec2(480.0, 300.0), vec2(300.0, 200.0)];

    /// Themes whose relief is low, narrow, at the bottom or has no room at all.
    fn cramped() -> Vec<String> {
        let mut details = Vec::new();
        for low in ["0", "1", "5", "12", "21", "30", "60", "120"] {
            for (rows, order) in [
                (format!("\"60\", \"1fr\", \"27vh\", \"{low}\""), "levels\ntitle\ntimeline\nrelief"),
                (format!("\"60\", \"{low}\", \"1fr\", \"27vh\""), "levels\nrelief\ntitle\ntimeline"),
            ] {
                details.push(format!("padding = 0\ncolumns = [\"1fr\"]\nrows = [{rows}]\nrow_gap = 0\nlayout = \"\"\"\n{order}\n\"\"\""));
            }
        }
        for narrow in ["1", "20", "90", "200"] {
            for order in ["levels title\nrelief title\ntimeline title", "levels levels\nrelief relief\ntimeline title"] {
                details.push(format!("padding = 0\ncolumns = [\"{narrow}\", \"1fr\"]\nrows = [\"60\", \"1fr\", \"27vh\"]\nlayout = \"\"\"\n{order}\n\"\"\""));
            }
        }
        details.push("rows = [\"60\", \"1fr\", \"700\", \"60\"]\nlayout = \"\"\"\nlevels\nrelief\ntimeline\ncontrols\n\"\"\"".into());
        details
    }

    fn without_queue(detail: &str, window: Vec2) -> TestApp {
        let mut test = TestApp::new(window);
        test.pick(read(&format!("format = 2\nname = \"Test\"\n[main]\n{WITHOUT_QUEUE}\n[detail]\n{detail}")).unwrap_or_else(|problem| panic!("{problem}: {detail}")));
        test.app.stage.painter.set_state(State::Works);
        test.app.queue = (1..=6).map(song).collect();
        test.step = 1.0 / 60.0;
        frames(&mut test, 5);
        test
    }

    #[test]
    fn a_cramped_relief_never_crashes() {
        let mut found = 0;
        for (window, detail) in WINDOWS.into_iter().flat_map(|window| cramped().into_iter().map(move |detail| (window, detail))) {
            let mut test = without_queue(&detail, window);
            test.app.now_open = true;
            frames(&mut test, 2);
            test.app.stage.view.wish(Wish::Level(Level::Queue));
            frames(&mut test, 150);
            for (_, body) in bodies(&test) {
                for share in [0.02, 0.1, 0.3, 0.5, 0.7, 0.9] {
                    let at = body.lerp_inside(vec2(0.5, share));
                    test.frame(vec![Event::PointerMoved(at)]);
                    test.frame(vec![]);
                    for remover in test.app.stage.row.iter().filter_map(|shown| shown.remover) {
                        found += 1;
                        let seen = Rect::from_min_size(Pos2::ZERO, window).expand(0.01);
                        // a click counts only in the area of the relief
                        let seen = seen.intersect(Rect::everything_below(place(&test, "relief").top() - 0.01)).intersect(Rect::everything_above(place(&test, "relief").bottom() + 0.01));
                        assert!(remover.is_positive() && seen.contains_rect(remover), "{remover} in {window}: {detail}");
                    }
                }
            }
        }
        assert!(found > 100, "{found}");
    }

    #[test]
    fn the_level_stands_in_only_if_a_cover_can_be_used() {
        let mut levels = 0;
        for (window, detail) in WINDOWS.into_iter().flat_map(|window| cramped().into_iter().map(move |detail| (window, detail))) {
            let mut test = without_queue(&detail, window);
            test.app.carry_out(Want::Queue);
            frames(&mut test, 300);
            if test.app.drawer == Some(Drawer::Queue) {
                assert!(!test.app.now_open);
                continue;
            }
            levels += 1;
            assert_eq!(level(&test), Some(Level::Queue), "{window}: {detail}");
            let removed = bodies(&test).into_iter().any(|(_, body)| {
                (1..20).any(|share| {
                    test.frame(vec![Event::PointerMoved(body.lerp_inside(vec2(0.5, share as f32 / 20.0)))]);
                    test.frame(vec![]);
                    let Some(remover) = test.app.stage.row.iter().find_map(|shown| shown.remover) else { return false };
                    test.click(remover.center());
                    queue(&test).len() == 5
                })
            });
            assert!(removed, "no song can be removed in {window}: {detail}");
        }
        assert!(levels > 10, "{levels}");
        for detail in [cramped().pop().unwrap(), VIEW.replace("27vh", "8")] {
            let mut test = without_queue(&detail, vec2(900.0, 600.0));
            test.app.carry_out(Want::Queue);
            assert_eq!(test.app.drawer, Some(Drawer::Queue), "{detail}");
        }
    }

    #[test]
    fn floods_relief_has_room_in_every_window() {
        for window in [vec2(300.0, 300.0), vec2(400.0, 300.0), vec2(480.0, 300.0), vec2(640.0, 400.0), vec2(899.0, 600.0), vec2(960.0, 600.0), WINDOW, vec2(2560.0, 1440.0)] {
            let mut test = flood(window);
            assert!(test.app.has_queue_level(), "{window}");
            test.app.now_open = true;
            rest(&mut test);
            assert!(test.app.has_queue_level(), "{window}");
        }
    }

    #[test]
    fn whether_there_is_room_changes_once_on_the_way() {
        let detail = "columns = [\"1fr\"]\nrows = [\"auto\", \"1fr\", \"300\", \"60\"]\nlayout = \"\"\"\nhead\nrelief\ntimeline\ncontrols\n\"\"\"\n[detail.head]\ncolumns = [\"1fr\", \"auto\"]\nrows = [\"auto\"]\nlayout = \"title levels\"\n";
        for size in [20.0, 47.0, 61.5, 83.0] {
            turns_once(&format!("{detail}[detail.title]\nfont = \"display\"\nsize = {size}\n"), |step| vec2(900.0, 400.0 + step));
        }
        // here the width of the title decides, which is only estimated while the view is closed
        let detail = "columns = [\"auto\", \"1fr\"]\nrows = [\"60\", \"1fr\", \"27vh\", \"60\"]\nlayout = \"\"\"\nlevels levels\nrelief relief\ntitle timeline\ncontrols controls\n\"\"\"\n";
        for size in [20.0, 33.0, 47.0] {
            turns_once(&format!("{detail}[detail.title]\nfont = \"display\"\nsize = {size}\n"), |step| vec2(200.0 + step, 900.0));
        }
    }

    fn turns_once(detail: &str, window: impl Fn(f32) -> Vec2) {
        let mut test = without_queue(detail, window(0.0));
        let mut answers = Vec::new();
        for step in 0..400 {
            test.window = window(step as f32);
            test.frame(vec![]);
            answers.push(test.app.has_queue_level());
        }
        let turns: Vec<usize> = (1..answers.len()).filter(|at| answers[*at] != answers[at - 1]).collect();
        assert!(!answers[0] && turns.len() == 1, "{turns:?}, first {}", answers[0]);
        for step in turns[0].saturating_sub(3)..=turns[0] + 3 {
            let mut test = without_queue(detail, window(step as f32));
            let before = test.app.has_queue_level();
            for now_open in [true, false] {
                test.app.now_open = now_open;
                for frame in 0..90 {
                    test.frame(vec![]);
                    assert_eq!(test.app.has_queue_level(), before, "{step}, open: {now_open}, frame {frame}");
                }
            }
        }
    }

    /// "Queue" in the "…" menu, where the button has no room.
    #[test]
    fn the_queue_in_the_menu_obeys_the_keyboard_too() {
        use eframe::egui::Key;
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let go_to = |test: &mut TestApp, at: Pos2| {
            let found = (0..200).any(|_| {
                test.frame(vec![key(Key::Tab)]);
                test.frame(vec![]);
                let focus = test.ctx.memory(|memory| memory.focused());
                focus.and_then(|id| test.ctx.read_response(id)).is_some_and(|resp| resp.rect.contains(at) && resp.rect.height() < 60.0)
            });
            assert!(found, "Tab does not reach {at}");
            test.frame(vec![key(Key::Enter)]);
            frames(test, 5);
        };
        for by_keyboard in [true, false] {
            let mut test = flood(vec2(480.0, 300.0));
            test.step = 1.0 / 60.0;
            let more = rest(&mut test).texts(icons::DOTS_THREE).last().unwrap().center();
            if by_keyboard { go_to(&mut test, more) } else { drop(test.click(more)) }
            let entry = frames(&mut test, 5).containing(icons::QUEUE).last().unwrap().center();
            if by_keyboard { go_to(&mut test, entry) } else { drop(test.click(entry)) }
            assert_eq!((test.app.drawer, test.app.now_open), (by_keyboard.then_some(Drawer::Queue), !by_keyboard));
        }
    }

    fn uneven_queue() -> TestApp {
        let mut test = queue_of(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        for (song, length) in test.app.queue.iter_mut().zip([200, 200, 90, 400, 150, 320, 60, 240, 500, 100, 180, 300]) {
            song.duration = length;
        }
        frames(&mut test, 400);
        test
    }

    #[test]
    fn a_double_click_on_a_cover_plays_it() {
        for place in [0, 2, 3, 4, 5, 6] {
            for clicks in [2, 3] {
                for waits in [0, 1, 5, 12, 17, 25] {
                    let mut test = uneven_queue();
                    let (id, body) = bodies(&test)[place];
                    let at = body.center();
                    for _ in 0..clicks {
                        test.frame(button(at, true));
                        test.frame(button(at + vec2(2.0, 0.0), false));
                        frames(&mut test, waits + 1);
                    }
                    assert_eq!((plays(&test), queue(&test).len()), ((id as usize - 1, id, true), 12), "{clicks} clicks, {waits} frames between");
                    frames(&mut test, 400);
                    let current = test.app.stage.drawn.iter().find(|(own, _)| *own == id).unwrap().1.body().center();
                    test.click(current);
                    assert!(!test.app.playing, "a later click pauses");
                    test.click(current);
                    assert!(test.app.playing, "it is no double-click after a pause");
                }
            }
        }
    }

    #[test]
    fn a_later_click_at_the_same_place_pauses() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        let at = on_cover(&test, 0);
        test.click(at);
        assert_eq!(plays(&test), (0, 1, true));
        frames(&mut test, 33);
        test.click(at);
        assert_eq!(plays(&test), (0, 1, false));
    }

    #[test]
    fn a_removal_is_forgotten_when_the_view_opens_again() {
        let mut test = queue_of(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let x = remover(&mut test, 3);
        test.click(x);
        assert_eq!(test.app.stage.removed_at, Some(x));
        test.app.now_open = false;
        frames(&mut test, 60);
        test.app.now_open = true;
        frames(&mut test, 60);
        assert_eq!(test.app.stage.removed_at, None);
    }

    #[test]
    fn a_quick_click_elsewhere_still_counts() {
        let mut test = queue_of(&[1, 2, 3, 4]);
        let (first, second) = (on_cover(&test, 2), on_cover(&test, 3));
        test.frame(button(first, true));
        test.frame(button(first, false));
        assert_eq!(plays(&test).1, 3);
        test.frame(button(second, true));
        test.frame(button(second, false));
        assert_eq!(plays(&test).1, 4);
    }

    #[test]
    fn a_click_after_a_removal_only_removes() {
        for place in 2..7 {
            for waits in [0, 1, 10, 30, 120] {
                let mut test = uneven_queue();
                let x = remover(&mut test, place);
                for _ in 0..4 {
                    test.frame(button(x, true));
                    test.frame(button(x + vec2(1.0, 1.0), false));
                    frames(&mut test, waits + 1);
                }
                assert!((8..12).contains(&queue(&test).len()));
                assert_eq!(plays(&test), (1, 2, true), "at {place}, {waits} frames between");
                // from another place it plays again
                frames(&mut test, 400);
                let (id, body) = bodies(&test)[3];
                test.click(body.center());
                assert_eq!((plays(&test).1, plays(&test).2), (id, true));
            }
        }
    }

    #[test]
    fn a_button_that_comes_to_lie_under_the_pointer_still_removes() {
        let mut test = queue_of(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        let x = remover(&mut test, 3);
        for left in [11, 10, 9] {
            test.frame(button(x, true));
            test.frame(button(x, false));
            frames(&mut test, 400);
            assert_eq!((queue(&test).len(), plays(&test)), (left, (1, 2, true)));
        }
    }

    #[test]
    fn a_cover_with_the_focus_says_which_song_it_is() {
        use eframe::egui::Key;
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let mut test = queue_of(&[1, 2, 3, 4]);
        test.frame(vec![Event::PointerMoved(pos2(5.0, 5.0))]);
        let mut said = Vec::new();
        for _ in 0..40 {
            test.frame(vec![key(Key::Tab)]);
            let drawn = frames(&mut test, 3);
            let hints: Vec<u64> = (1..=4).filter(|id| drawn.contains(&format!("Song {id} · Artist {}", 10 + id)) || drawn.contains(&format!("Song {id} · Artist {id}"))).collect();
            assert!(hints.len() < 2, "{hints:?}");
            if let Some(id) = hints.first().filter(|id| !said.contains(*id)) {
                said.push(*id);
                test.frame(vec![key(Key::Enter)]);
                let current = plays(&test).1;
                assert_eq!(current, *id);
                frames(&mut test, 200);
            }
        }
        said.sort_unstable();
        assert_eq!(said, [1, 2, 3, 4]);
    }

    #[test]
    fn the_hint_names_what_enter_plays_and_not_what_the_pointer_rests_on() {
        use eframe::egui::Key;
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let hints = |drawn: &Drawn| (1..=4).filter(|id| drawn.contains(&format!("Song {id} · "))).collect::<Vec<u64>>();
        let mut test = queue_of(&[1, 2, 3, 4]);
        let place = bodies(&test).iter().position(|(id, _)| *id == 2).unwrap();
        let at = on_cover(&test, place);
        test.frame(vec![Event::PointerMoved(at)]);
        assert_eq!(hints(&frames(&mut test, 90)), [2]);
        let third = eframe::egui::Id::new(("queue cover", 3_u64, 2_usize, None::<crate::jam::room::EntryId>));
        let found = (0..60).any(|_| {
            test.frame(vec![key(Key::Tab)]);
            test.frame(vec![]);
            test.ctx.memory(|memory| memory.focused()) == Some(third)
        });
        assert!(found);
        assert_eq!(hints(&frames(&mut test, 60)), [3]);
        test.frame(vec![Event::PointerMoved(at + vec2(3.0, 0.0))]);
        assert_eq!(hints(&frames(&mut test, 90)), [3], "Enter still plays it");
        test.frame(vec![key(Key::Enter)]);
        assert_eq!(plays(&test).1, 3);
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

    const LINK: &str = "Playing from Evening";

    /// The queue of covers of Flood, started from this list.
    fn covers_from(window: Vec2, list: Option<&str>) -> TestApp {
        let mut test = started("flood", window, true);
        test.app.playing_from = list.map(Into::into);
        test.app.stage.view.wish(Wish::Level(Level::Queue));
        rest(&mut test);
        assert_eq!(level(&test), Some(Level::Queue), "{window}");
        test
    }

    #[test]
    fn the_covers_name_the_list() {
        for window in [WINDOW, vec2(760.0, 600.0), vec2(760.0, 440.0)] {
            assert!(!covers_from(window, None).frame(vec![]).contains("Playing from"), "{window}");
            let mut test = covers_from(window, Some("Evening"));
            let drawn = test.frame(vec![]);
            let [link, list] = [LINK, "List"].map(|text| *drawn.texts(text).first().unwrap_or_else(|| panic!("{window}: no {text}")));
            let scene = test.app.stage.scene.as_ref().unwrap();
            assert!((link.left() - scene.area.left() - scene.now.margins[0]).abs() < 2.0, "{window}: {link:?} in {:?}", scene.area);
            assert!((link.center().y - list.center().y).abs() < 2.0 && link.right() < list.left(), "{window}: {link:?}, {list:?}");
            test.click(link.center());
            assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some("Evening"), "{window}");
            assert!(!test.app.now_open);
        }
    }

    #[test]
    fn a_long_name_leaves_room_for_the_others_on_the_line() {
        for width in (300..=1440).step_by(60) {
            let mut test = covers_from(vec2(1440.0, 600.0), Some("Evening"));
            test.window.x = width as f32;
            test.app.playlists[1].title = "Songs for a very long evening ".repeat(8);
            let has_more = width % 120 == 0;
            test.app.queue.truncate(if has_more { 4 } else { 2 });
            let drawn = rest(&mut test);
            let Some(link) = drawn.containing("Playing from").first().copied() else {
                assert!(width < 700, "{width}: there is room");
                continue;
            };
            let others: Vec<Rect> = ["List", "Clear", NOTHING_LEFT].iter().flat_map(|text| drawn.texts(text)).filter(|other| (other.center().y - link.center().y).abs() < 10.0).collect();
            assert!(!others.is_empty() || !has_more, "{width}");
            assert!(link.width() > 90.0 && others.iter().all(|other| link.right() + super::TEXT_GAP - 2.0 <= other.left()), "{width}: {link:?} and {others:?}");
        }
        let mut test = covers_from(WINDOW, Some("Evening"));
        test.window.x = 240.0;
        assert!(!rest(&mut test).contains("Playing from"), "there is no room");
    }

    #[test]
    fn the_covers_below_the_name_keep_their_clicks() {
        for window in [WINDOW, vec2(760.0, 600.0), vec2(760.0, 440.0)] {
            for place in [0, 2, 3] {
                let mut test = covers_from(window, Some("Evening"));
                let id = bodies(&test)[place].0;
                let at = on_cover(&test, place);
                test.click(at);
                assert_eq!(test.app.current.as_ref().unwrap().id, id, "{window}, {place}");

                let mut test = covers_from(window, Some("Evening"));
                let at = remover(&mut test, place);
                test.click(at);
                assert!(!queue(&test).contains(&id), "{window}, the button on {place}");
            }
        }
    }
}
