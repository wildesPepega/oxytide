//! The queue, or the jam in its place.

use std::time::Duration;

use eframe::egui::scroll_area::ScrollAreaOutput;
use eframe::egui::{self, pos2, vec2, CursorIcon, Id, Key, Pos2, Rangef, Rect, RichText, Sense, TextStyle, TextWrapMode, UiBuilder, WidgetText};

use crate::app::{paint_cover, underline, want_cover_ahead, App, Textures, COVERS_AHEAD, COVER_ROW};
use crate::jam::room::EntryId;
use crate::model::Track;
use crate::theme::look;
use crate::ui::{self, icons, pointer_on_hover};

pub const CLOSE: f32 = 28.0;
const ROW: f32 = 50.0;
/// With "added by".
const JAM_ROW: f32 = 62.0;
const GAP: f32 = 2.0;
/// This near to its upper or lower edge the list scrolls while a song is dragged, at the edge with `FASTEST` points a second.
const EDGE: f32 = 40.0;
const FASTEST: f32 = 600.0;
pub const FADED: f32 = 0.4;
pub(super) const PLAYING_FROM: &str = "Playing from";

/// The mouse button went down on a song of the list. It is dragged once the pointer has moved away from there.
pub struct RowDrag {
    entry: Option<EntryId>,
    /// Its place in `songs`.
    from: usize,
    /// Those that followed the current one, in the order they play in.
    songs: Vec<u64>,
    held: Held,
}

/// The pointer since the mouse button went down on a row.
pub struct Held {
    pressed_at: Pos2,
    pub pointer: Pos2,
    /// It has moved too far for a click.
    pub is_moving: bool,
    /// When the list was last drawn.
    pass: u64,
}

impl Held {
    pub fn new(ctx: &egui::Context) -> Self {
        let at = ctx.input(|i| i.pointer.press_origin().or(i.pointer.interact_pos())).unwrap_or_default();
        Self { pressed_at: at, pointer: at, is_moving: false, pass: ctx.cumulative_pass_nr() }
    }

    /// Whether its list was drawn just before.
    pub fn is_shown(&self, ctx: &egui::Context) -> bool {
        self.pass + 1 >= ctx.cumulative_pass_nr()
    }

    pub fn follow(&mut self, ctx: &egui::Context) {
        let slack = ctx.options(|options| options.input_options.max_click_dist);
        self.pass = ctx.cumulative_pass_nr();
        self.pointer = ctx.input(|i| i.pointer.interact_pos()).unwrap_or(self.pointer);
        self.is_moving |= self.pointer.distance(self.pressed_at) > slack;
    }
}

/// Rows of songs that can be dragged, which are all of one height.
#[derive(Clone, Copy)]
pub struct Rows {
    pub list: Rect,
    pub height: f32,
    pub gap: f32,
    pub count: usize,
}

impl Rows {
    fn step(&self) -> f32 {
        self.height + self.gap
    }

    fn row(&self, row: usize) -> Rect {
        Rect::from_min_size(pos2(self.list.left(), self.list.top() + row as f32 * self.step()), vec2(self.list.width(), self.height))
    }

    fn within(&self, view: Rangef) -> std::ops::Range<usize> {
        let at = |y: f32| ((y - self.list.top()) / self.step()).max(0.0) as usize;
        at(view.min)..(at(view.max) + 1).min(self.count)
    }

    /// Where a song that is let go at `y` goes: the number of rows above the gap and its new place. `None` if it stays.
    fn target(&self, y: f32, from: usize) -> Option<(usize, usize)> {
        let gap = (((y - self.list.top()) / self.step()).round().max(0.0) as usize).min(self.count);
        let to = gap - usize::from(gap > from);
        (to != from).then_some((gap, to))
    }

    /// Draws the line where the song of row `from` goes when it is let go at `y`, and answers its new place.
    pub fn show_target(&self, ui: &egui::Ui, y: f32, from: usize) -> Option<usize> {
        let view = ui.clip_rect().y_range();
        let (gap, to) = self.target(y.max(view.min).min(view.max), from)?;
        let y = (self.row(gap).top() - self.gap / 2.0).min(self.list.bottom() - 1.0);
        let line = Rect::from_x_y_ranges(self.list.x_range().shrink(8.0), Rangef::new(y - 1.0, y + 1.0));
        ui.painter().rect_filled(line, 1.0, look().accent);
        Some(to)
    }
}

impl App {
    pub(super) fn piece_queue(&mut self, ui: &mut egui::Ui) {
        if self.queue_panel(ui) {
            self.queue_open = false;
        }
    }

    /// The answer is whether the button to close it was clicked.
    pub(super) fn queue_panel(&mut self, ui: &mut egui::Ui) -> bool {
        enum Act {
            Jump(usize),
            Remove(usize),
            Press(usize),
            Clear,
            ToPlaying,
            Menu(egui::Response, Option<usize>),
        }
        let mut act: Option<Act> = None;
        let mut close = false;

        let in_jam = self.in_jam();
        let mut tab = None;
        let mut save = false;
        // whether "Save" still has to be drawn
        let mut saves = !self.queue.is_empty() && !(in_jam && self.jam_tab);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            if in_jam {
                // the jam has a tab of its own next to the queue
                if ui::pill(ui, "Queue", !self.jam_tab, 64.0).clicked() {
                    tab = Some(false);
                }
                if ui::pill(ui, &format!("{}  Jam", icons::USERS_THREE), self.jam_tab, 64.0).clicked() {
                    tab = Some(true);
                }
            } else {
                title_before(ui, ui::display(RichText::new("Queue").size(18.0)), CLOSE);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = close_button(ui);
                let width = WidgetText::from(quiet("Save")).into_galley(ui, Some(TextWrapMode::Extend), f32::INFINITY, TextStyle::Body).size().x;
                if saves && width <= ui.available_width() {
                    save = quiet_link(ui, "Save");
                    saves = false;
                }
            });
        });
        // the fonts of a theme can leave no room for it up there
        if saves {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(8.0);
                    save = quiet_link(ui, "Save");
                });
            });
        }
        ui.add_space(8.0);
        if save {
            self.ask_to_save_queue();
        }
        if let Some(t) = tab {
            self.jam_tab = t;
        }
        if in_jam && self.jam_tab {
            self.jam_panel(ui);
            return close;
        }

        self.keep_queue_menu(ui.ctx(), false);
        let ctx = ui.ctx().clone();
        let (is_pressed, is_down, is_released) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released()));
        let (pointer, touches) = ctx.input(|i| (i.pointer.interact_pos(), i.any_touches()));
        if is_pressed {
            self.is_touched = touches;
        }
        let mut drag = self.row_drag.take().filter(|drag| drag.held.is_shown(&ctx) && self.is_as_pressed(drag));
        if let Some(drag) = &mut drag {
            drag.held.follow(&ctx);
        }
        let dragged = drag.as_ref().filter(|drag| drag.held.is_moving);

        let first = self.place() + 1;
        let count = self.count_upcoming();
        let by_mouse = !self.is_touched && (is_down || is_released);
        let mut want = Vec::new();
        let mut list = egui::ScrollArea::vertical()
            .id_salt("queue_scroll")
            .auto_shrink([false, false])
            .drag_to_scroll(drag.is_none() && !by_mouse)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = GAP;
                if let Some(track) = &self.current {
                    queue_heading(ui, "Now playing", None);
                    if let Some(list) = self.playing_list() {
                        if playing_from(ui, &list.title) {
                            act = Some(Act::ToPlaying);
                        }
                    } else {
                        ui.skip_ahead_auto_ids(1);
                    }
                    let added_by = self.jam_added_now();
                    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), if added_by.is_some() { JAM_ROW } else { ROW }));
                    queue_row(ui, &self.textures, rect, track, None, added_by.as_deref(), &mut want);
                    // no stop for the Tab key
                    let resp = ui.interact(rect, ui.id().with(("current queue row", track.id)), Sense::CLICK);
                    if resp.secondary_clicked() {
                        act = Some(Act::Menu(resp, None));
                    }
                }
                if count == 0 {
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.label(RichText::new("No more tracks in the queue.").color(look().text_dim));
                    });
                    return None;
                }
                if queue_heading(ui, "Next up", Some("Clear")) {
                    act = Some(Act::Clear);
                }
                let height = if in_jam { JAM_ROW } else { ROW };
                let (_, list) = ui.allocate_space(vec2(ui.available_width(), count as f32 * (height + GAP) - GAP));
                let rows = Rows { list, height, gap: GAP, count };
                let view = ui.clip_rect().y_range();
                // one more at each end, for the Tab key to go on to
                let drawn = rows.within(view.expand(rows.step()));
                let goes_on = ui.input(|input| input.key_pressed(Key::Tab));
                let mut near = Vec::new();
                for row in rows.within(view.expand(COVERS_AHEAD)) {
                    let Some((index, track)) = self.song_at(first + row) else { continue };
                    let rect = rows.row(row);
                    if !drawn.contains(&row) {
                        want_cover_ahead(ui, rect, track, &mut want);
                        continue;
                    }
                    let id = self.jam_entry_at(index).map_or_else(|| ui.id().with(("queue row", track.id, index)), |entry| ui.id().with(("queue row", entry)));
                    if goes_on {
                        near.push((id, rect));
                    }
                    let coming = Coming { id, drags: dragged.is_some(), is_dragged: dragged.is_some_and(|drag| drag.from == row) };
                    match queue_row(ui, &self.textures, rect, track, Some(&coming), self.jam_added_by(index).as_deref(), &mut want) {
                        QueueClick::Play => act = Some(Act::Jump(index)),
                        QueueClick::Remove => act = Some(Act::Remove(index)),
                        QueueClick::Press => act = Some(Act::Press(row)),
                        QueueClick::Menu(resp) => act = Some(Act::Menu(resp, Some(index))),
                        QueueClick::None => {}
                    }
                }
                // Tab goes on during the frame, and back to a row that was drawn before
                let focused = ui.memory(egui::Memory::focused);
                if let Some((_, rect)) = near.into_iter().find(|(id, _)| Some(*id) == focused) {
                    ui.scroll_to_rect(rect.expand(GAP), None);
                }
                let dragged = dragged?;
                rows.show_target(ui, dragged.held.pointer.y, dragged.from)
            });
        let to = list.inner;
        if let Some(drag) = drag {
            if drag.held.is_moving && is_down {
                ctx.set_cursor_icon(CursorIcon::Grabbing);
                scroll_at_edges(&ctx, &mut list, drag.held.pointer.y);
            }
            if is_down && !is_released {
                self.row_drag = Some(drag);
            } else if let Some(to) = to {
                self.queue_move(first + drag.from, first + to);
            }
        }
        self.request_all(want);

        match act {
            Some(Act::Jump(idx)) => {
                let click = pointer.filter(|_| is_released).map(|at| (at, ctx.input(|i| i.time)));
                let is_second = click.is_some_and(|(at, time)| self.is_double_click(ui, at, time));
                self.stage.started = click;
                if !is_second {
                    self.queue_jump(idx);
                }
            }
            Some(Act::Remove(idx)) => self.queue_remove(idx),
            Some(Act::Press(row)) => {
                let entry = self.song_at(first + row).and_then(|(index, _)| self.jam_entry_at(index));
                let songs = (first..first + count).filter_map(|place| Some(self.song_at(place)?.1.id)).collect();
                self.row_drag = Some(RowDrag { entry, from: row, songs, held: Held::new(&ctx) });
            }
            Some(Act::Clear) => self.clear_queue(),
            Some(Act::ToPlaying) => self.go_to_playing(),
            Some(Act::Menu(resp, index)) if self.row_drag.as_ref().is_none_or(|drag| !drag.held.is_moving) => {
                // a finger that rests on the handle would lift the song next
                self.row_drag = None;
                let song = index.map_or(self.current.as_ref(), |index| self.queue.get(index)).cloned();
                song.into_iter().for_each(|song| self.open_queue_menu(resp.clone(), song, index, false));
            }
            Some(Act::Menu(..)) | None => {}
        }
        close
    }

    fn is_as_pressed(&self, drag: &RowDrag) -> bool {
        let first = self.place() + 1;
        let entry = self.song_at(first + drag.from).and_then(|(index, _)| self.jam_entry_at(index));
        let is_there = |(row, id): (usize, &u64)| self.song_at(first + row).is_some_and(|(_, song)| song.id == *id);
        self.count_upcoming() == drag.songs.len() && entry == drag.entry && drag.songs.iter().enumerate().all(is_there)
    }

    /// The song stays where it is. Returns whether one was dragged.
    pub(in crate::app) fn end_row_drag(&mut self, ctx: &egui::Context) -> bool {
        self.row_drag.take().is_some_and(|drag| drag.held.is_moving && drag.held.is_shown(ctx))
    }
}

pub fn scroll_at_edges<R>(ctx: &egui::Context, list: &mut ScrollAreaOutput<R>, y: f32) {
    let view = list.inner_rect.y_range();
    let near = |way: f32| ((EDGE - way) / EDGE).clamp(0.0, 1.0);
    let speed = (near(view.max - y) - near(y - view.min)) * FASTEST;
    let end = (list.content_size.y - view.span()).max(0.0);
    let offset = (list.state.offset.y + speed * ui::frame_time(ctx)).clamp(0.0, end);
    if offset != list.state.offset.y {
        list.state.offset.y = offset;
        list.state.store(ctx, list.id);
        ui::repaint_in(ctx, Duration::ZERO);
    }
}

/// At the start of a row whose end belongs to a button this wide. The fonts of a theme can have letters several
/// times as wide as today's.
pub fn title_before(ui: &mut egui::Ui, title: RichText, button: f32) {
    let room = (ui.available_width() - ui.spacing().item_spacing.x - button).max(0.0);
    let title = WidgetText::from(title).into_galley(ui, Some(TextWrapMode::Truncate), room, TextStyle::Body);
    ui.label(title);
}

pub fn close_button(ui: &mut egui::Ui) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(CLOSE), egui::Sense::click());
    pointer_on_hover(&resp);
    let color = if resp.hovered() { look().text } else { look().text_dim };
    ui::paint_icon(ui.painter(), rect.center(), icons::X, 17.0, color, egui::FontFamily::Proportional);
    resp.clicked()
}

enum QueueClick {
    None,
    Play,
    Remove,
    /// The mouse button went down where the song can be dragged.
    Press,
    Menu(egui::Response),
}

/// A song that is still to play.
struct Coming {
    id: Id,
    /// A song of the list is dragged now.
    drags: bool,
    /// It is this one.
    is_dragged: bool,
}

fn quiet(label: &str) -> RichText {
    RichText::new(label).size(12.5).color(look().text_dim)
}

fn quiet_link(ui: &mut egui::Ui, label: &str) -> bool {
    let resp = ui.add(egui::Label::new(quiet(label)).sense(Sense::click()));
    pointer_on_hover(&resp);
    resp.clicked()
}

/// Small heading in the queue; returns true if its action link was clicked.
fn queue_heading(ui: &mut egui::Ui, title: &str, action: Option<&str>) -> bool {
    let mut clicked = false;
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        title_before(ui, ui::strong(RichText::new(title).size(13.5).color(look().text_dim)), if action.is_some() { 60.0 } else { 0.0 });
        if let Some(label) = action {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                clicked = quiet_link(ui, label);
            });
        }
    });
    ui.add_space(2.0);
    clicked
}

/// The answer is whether the name of the list was clicked.
fn playing_from(ui: &mut egui::Ui, list: &str) -> bool {
    let line = vec2(ui.available_width(), 18.0);
    let resp = ui.allocate_ui_with_layout(line, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.add_space(8.0);
        ui.label(quiet(PLAYING_FROM));
        let room = (ui.available_width() - 8.0).max(0.0);
        let name = WidgetText::from(quiet(list).color(look().text)).into_galley(ui, Some(TextWrapMode::Truncate), room, TextStyle::Body);
        ui.add(egui::Label::new(name).sense(Sense::click()))
    });
    let resp = resp.inner;
    pointer_on_hover(&resp);
    if resp.hovered() {
        underline(ui, resp.rect);
    }
    ui.add_space(6.0);
    resp.clicked()
}

/// One compact queue entry; the current track is not clickable.
fn queue_row(
    ui: &mut egui::Ui,
    textures: &Textures,
    rect: Rect,
    track: &Track,
    coming: Option<&Coming>,
    added_by: Option<&str>,
    want: &mut Vec<String>,
) -> QueueClick {
    let l = look();
    let resp = coming.map(|coming| ui.interact(rect, coming.id, Sense::click()));
    if !ui.is_rect_visible(rect) {
        want_cover_ahead(ui, rect, track, want);
        return QueueClick::None;
    }
    let mut row = ui.new_child(UiBuilder::new().id_salt(coming.map(|coming| coming.id)).max_rect(rect));
    let ui = &mut row;
    if coming.is_some_and(|coming| coming.is_dragged) {
        ui.multiply_opacity(FADED);
    }
    let hovered = ui::is_pointed_at(ui, rect) && !coming.is_some_and(|coming| coming.drags);
    if let Some(resp) = &resp {
        if hovered {
            pointer_on_hover(resp);
            ui.painter().rect_filled(rect, l.round(10.0), l.card);
        }
    } else {
        ui::paint_current_row(ui.painter(), rect);
    }
    let url = track.cover_url(COVER_ROW);
    let cover_rect = Rect::from_center_size(pos2(rect.left() + 30.0, rect.center().y), vec2(38.0, 38.0));
    paint_cover(ui, textures, url.as_deref(), cover_rect);
    if let Some(u) = url {
        want.push(u);
    }

    let end = if resp.is_some() { 62.0 } else { 40.0 };
    let text_rect = Rect::from_min_max(pos2(rect.left() + 58.0, rect.top() + 8.0), pos2(rect.right() - end, rect.bottom() - 6.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(text_rect).layout(egui::Layout::top_down(egui::Align::Min)));
    child.spacing_mut().item_spacing.y = 1.0;
    let title = RichText::new(&track.title).size(14.0);
    child.add(egui::Label::new(if resp.is_none() { ui::strong(title.color(l.accent)) } else { title }).truncate());
    child.add(egui::Label::new(RichText::new(track.artist_name()).size(12.0).color(l.text_dim)).truncate());
    if let Some(name) = added_by {
        child.add(egui::Label::new(RichText::new(format!("added by {name}")).size(10.5).color(l.text_dim)).truncate());
    }

    let Some(resp) = resp else { return QueueClick::None };
    let (is_pressed, touches, has_touch_screen) = ui.input(|input| (input.pointer.primary_pressed(), input.any_touches(), input.has_touch_screen()));
    let mut result = if is_pressed && !touches && resp.is_pointer_button_down_on() { QueueClick::Press } else { QueueClick::None };
    if clicked_here(ui, &resp) {
        result = QueueClick::Play;
    }
    if resp.secondary_clicked() {
        result = QueueClick::Menu(resp.clone());
    }
    // a finger points at nothing before it touches
    if hovered || has_touch_screen {
        let handle = drag_handle(ui, pos2(rect.right() - 47.0, rect.center().y), resp.id.with("handle"));
        if is_pressed && handle.is_pointer_button_down_on() {
            result = QueueClick::Press;
        }
        if handle.secondary_clicked() {
            result = QueueClick::Menu(resp.clone());
        }
    }
    if hovered {
        let place = Rect::from_center_size(pos2(rect.right() - 20.0, rect.center().y), vec2(28.0, 28.0));
        let x = ui.interact(place, resp.id.with("remove"), Sense::click());
        pointer_on_hover(&x);
        let color = if x.hovered() { l.danger } else { l.text_dim };
        ui::paint_icon(ui.painter(), place.center(), icons::X, 16.0, color, egui::FontFamily::Proportional);
        if clicked_here(ui, &x) {
            result = QueueClick::Remove;
        }
        if x.secondary_clicked() {
            result = QueueClick::Menu(resp);
        }
    }
    result
}

/// Where a row can be dragged with a finger too.
pub fn drag_handle(ui: &egui::Ui, center: Pos2, id: Id) -> egui::Response {
    let place = Rect::from_center_size(center, vec2(26.0, 34.0));
    // no stop for the Tab key: with the keyboard it does nothing
    let handle = ui.interact(place, id, Sense::CLICK);
    if handle.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    let color = if handle.hovered() { look().text } else { look().text_dim };
    ui::paint_icon(ui.painter(), center, icons::DOTS_SIX_VERTICAL, 18.0, color, egui::FontFamily::Proportional);
    handle
}

/// Not if it has moved away from the pointer since the mouse button went down on it.
fn clicked_here(ui: &egui::Ui, resp: &egui::Response) -> bool {
    let is_here = || ui.input(|input| input.pointer.interact_pos()).is_some_and(|at| resp.rect.contains(at));
    resp.clicked() && (is_here() || !resp.clicked_by(egui::PointerButton::Primary))
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::Arc;

    use eframe::egui::{pos2, vec2, CursorIcon, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, Shape, TouchDeviceId, TouchId, TouchPhase};

    use super::super::tests::{flood, only, WINDOW};
    use super::super::Drawer;
    use crate::app::jam::tests::joins;
    use crate::app::{App, Dialog};
    use crate::app::test_app::{allocations, song, Drawn, TestApp};
    use crate::jam::clock::ClockView;
    use crate::jam::room::{After, Op, Room};
    use crate::ui::icons;

    /// The queue in the panel of Glass, at the first of these songs.
    pub(in super::super) fn panel(ids: impl IntoIterator<Item = u64>) -> TestApp {
        let mut test = TestApp::new(WINDOW);
        test.app.queue_open = true;
        plays(&mut test, ids);
        test
    }

    /// And in the drawer of Flood.
    pub(in super::super) fn drawer(ids: impl IntoIterator<Item = u64>) -> TestApp {
        let mut test = flood(WINDOW);
        plays(&mut test, ids);
        test.app.open_drawer(Drawer::Queue);
        settled(&mut test);
        test
    }

    pub(in super::super) const BOTH: [fn(Vec<u64>) -> TestApp; 2] = [|ids| panel(ids), |ids| drawer(ids)];

    fn plays(test: &mut TestApp, ids: impl IntoIterator<Item = u64>) {
        test.step = 1.0 / 64.0;
        test.app.play_tracks(ids.into_iter().map(song).collect(), 0, None);
        test.app.queue_edited = false;
        test.app.queue_steps.clear();
        settled(test);
    }

    pub(in super::super) fn settled(test: &mut TestApp) -> Drawn {
        for _ in 0..40 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    pub(in super::super) fn order(test: &TestApp) -> Vec<u64> {
        (0..test.app.queue.len()).map(|place| test.app.song_at(place).unwrap().1.id).collect()
    }

    fn row(test: &mut TestApp, id: u64) -> Pos2 {
        only(&test.frame(vec![]), &format!("Song {id}")).center()
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
    }

    fn press(test: &mut TestApp, pos: Pos2) {
        test.frame(vec![Event::PointerMoved(pos)]);
        test.frame(vec![Event::PointerMoved(pos)]);
        test.frame(vec![button(pos, true)]);
    }

    fn escape() -> Event {
        Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
    }

    /// Presses there and moves on. The mouse button stays down.
    fn drag(test: &mut TestApp, from: Pos2, to: Pos2) -> Drawn {
        press(test, from);
        test.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        test.frame(vec![Event::PointerMoved(to)]);
        test.frame(vec![])
    }

    /// The line where a song will go.
    fn lines(drawn: &Drawn) -> Vec<Rect> {
        let accent = crate::theme::look().accent;
        let is_line = |rect: &Rect| rect.height() < 3.0 && rect.width() > 200.0;
        drawn.shapes.iter().filter_map(|clipped| if let Shape::Rect(shape) = &clipped.shape { Some(shape).filter(|shape| shape.fill == accent).map(|shape| shape.rect) } else { None }).filter(is_line).collect()
    }

    #[test]
    fn a_row_is_dragged_to_another_place() {
        for (from, to, down, wanted) in [
            (2, 4, 10.0, [1, 3, 4, 2, 5, 6]),
            (2, 4, -10.0, [1, 3, 2, 4, 5, 6]),
            (5, 2, -10.0, [1, 5, 2, 3, 4, 6]),
            (3, 6, 200.0, [1, 2, 4, 5, 6, 3]),
            (4, 2, -300.0, [1, 4, 2, 3, 5, 6]),
        ] {
            for open in BOTH {
                let mut test = open((1..=6).collect());
                let (start, end) = (row(&mut test, from), row(&mut test, to));
                let drawn = drag(&mut test, start, end + vec2(0.0, down));
                assert_eq!((lines(&drawn).len(), drawn.cursor), (1, CursorIcon::Grabbing), "{from} to {to}");
                assert_eq!(order(&test), [1, 2, 3, 4, 5, 6], "it goes there when it is let go");
                test.frame(vec![button(end + vec2(0.0, down), false)]);
                assert_eq!((order(&test), test.app.queue_index), (wanted.to_vec(), 0), "{from} to {to}");
                assert!(test.app.queue_edited);
                assert!(lines(&test.frame(vec![])).is_empty());
                assert!(test.app.undo_queue() && !test.app.undo_queue(), "one step");
                assert_eq!(order(&test), [1, 2, 3, 4, 5, 6]);
            }
        }
    }

    #[test]
    fn the_row_that_is_dragged_is_faded() {
        let mut test = panel(1..=6);
        let (start, end) = (row(&mut test, 2), row(&mut test, 5));
        let opacity = |drawn: &Drawn, text: &str| {
            let is_it = |shape: &Shape| matches!(shape, Shape::Text(shape) if shape.galley.text() == text);
            let Some(Shape::Text(shape)) = drawn.shapes.iter().map(|clipped| &clipped.shape).find(|shape| is_it(shape)) else { panic!("no {text}") };
            shape.fallback_color.a()
        };
        let drawn = drag(&mut test, start, end);
        let [dragged, other] = ["Song 2", "Song 3"].map(|text| opacity(&drawn, text));
        assert!(dragged < other / 2, "{dragged} of {other}");
    }

    #[test]
    fn a_song_that_stays_is_no_change() {
        let mut test = panel(1..=6);
        let start = row(&mut test, 3);
        for down in [-20.0, 20.0] {
            let drawn = drag(&mut test, start, start + vec2(60.0, down));
            assert!(lines(&drawn).is_empty(), "it goes nowhere");
            test.frame(vec![button(start + vec2(60.0, down), false)]);
            assert_eq!((order(&test), test.app.queue_index), ((1..=6).collect(), 0), "it is no click either");
            assert!(!test.app.queue_edited && !test.app.undo_queue());
        }
    }

    #[test]
    fn a_song_is_dragged_in_the_shuffled_order() {
        let mut test = panel(1..=5);
        test.app.cfg.shuffle = true;
        (test.app.shuffle_order, test.app.shuffle_pos, test.app.queue_index) = (vec![3, 0, 2, 4, 1], 1, 0);
        let (start, end) = (row(&mut test, 2), row(&mut test, 3));
        drag(&mut test, start, end - vec2(0.0, 10.0));
        test.frame(vec![button(end - vec2(0.0, 10.0), false)]);
        assert_eq!(order(&test), [4, 1, 2, 3, 5]);
        assert!(test.app.queue.iter().map(|song| song.id).eq(1..=5));
    }

    #[test]
    fn a_song_is_dragged_in_a_jam() {
        let mut test = TestApp::new(WINDOW);
        test.app.queue_open = true;
        let mut ops = joins(&mut test, &[1, 2, 3, 4, 5], Some(2));
        settled(&mut test);
        assert_eq!(test.frame(vec![]).containing("added by").len(), 4);
        let (start, end) = (row(&mut test, 3), row(&mut test, 5));
        assert!((end.y - start.y - 2.0 * 64.0).abs() < 1.0, "the rows are higher");
        ops();
        drag(&mut test, start, end);
        test.frame(vec![button(end + vec2(0.0, 40.0), false)]);
        let asked = ops();
        let me = crate::jam::seal::SenderId::default();
        assert!(matches!(asked[..], [Op::Move { entry, after: After::Entry(before) }] if (entry, before) == ((me, 3), (me, 5))), "{asked:?}");
    }

    #[test]
    fn a_copy_of_the_song_that_takes_its_place_ends_the_drag() {
        let mut test = TestApp::new(WINDOW);
        test.app.queue_open = true;
        let mut ops = joins(&mut test, &[1, 2, 3, 4, 5], Some(2));
        let mut room = Room::clone(&test.app.jam.as_ref().unwrap().room);
        room.queue[3].track = song(3);
        let arrives = |test: &mut TestApp, room: &Room| test.app.jam_room(Arc::new(room.clone()), ClockView::default());
        arrives(&mut test, &room);
        settled(&mut test);
        let start = test.frame(vec![]).texts("Song 3")[0].center();
        let end = row(&mut test, 5) + vec2(0.0, 40.0);
        for is_swapped in [false, true] {
            ops();
            assert_eq!(lines(&drag(&mut test, start, end)).len(), 1);
            if is_swapped {
                room.queue.swap(2, 3);
            }
            arrives(&mut test, &room);
            test.frame(vec![button(end, false)]);
            assert_eq!(ops().len(), usize::from(!is_swapped), "swapped: {is_swapped}");
        }
    }

    #[test]
    fn a_click_still_plays() {
        for open in BOTH {
            let mut test = open((1..=6).collect());
            let start = row(&mut test, 3);
            press(&mut test, start);
            let drawn = test.frame(vec![Event::PointerMoved(start + vec2(0.0, 3.0))]);
            assert_eq!((test.app.queue_index, drawn.cursor), (0, CursorIcon::PointingHand), "nothing is dragged yet");
            test.frame(vec![button(start + vec2(0.0, 3.0), false)]);
            assert_eq!((test.app.queue_index, order(&test)), (2, (1..=6).collect()));
        }
    }

    #[test]
    fn a_song_is_played_and_reached_with_the_keyboard() {
        let mut test = drawer(1..=40);
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        for _ in 0..34 {
            test.frame(vec![key(Key::Tab)]);
            settled(&mut test);
        }
        test.frame(vec![key(Key::Enter)]);
        assert!(test.app.queue_index > 25, "at song {}", test.app.queue_index + 1);
    }

    #[test]
    fn escape_ends_only_the_drag() {
        let mut test = drawer(1..=6);
        let (start, end) = (row(&mut test, 2), row(&mut test, 5));
        drag(&mut test, start, end);
        let drawn = test.frame(vec![escape()]);
        assert!(lines(&drawn).is_empty());
        assert_eq!(test.app.drawer, Some(Drawer::Queue));
        let drawn = test.frame(vec![Event::PointerMoved(end + vec2(0.0, 30.0))]);
        assert!(lines(&drawn).is_empty(), "the same press does not lift it again");
        test.frame(vec![button(end, false)]);
        assert_eq!((order(&test), test.app.drawer), ((1..=6).collect(), Some(Drawer::Queue)));
        test.frame(vec![escape()]);
        assert_eq!(test.app.drawer, None, "the next one closes it");
    }

    #[test]
    fn what_covers_the_list_ends_the_drag() {
        type Cover = (&'static str, fn(&mut App), fn(&App) -> bool);
        let covers: [Cover; 4] = [
            ("the settings", |app| app.settings_open = true, |app| app.settings_open),
            ("a dialog", |app| app.dialog = Some(Dialog::Create { text: String::new() }), |app| app.dialog.is_some()),
            ("the profile menu", |app| app.profile_menu_open = true, |app| app.profile_menu_open),
            ("the credits", |app| app.open_drawer(Drawer::Credits), |app| app.drawer.is_some()),
        ];
        for (what, open, is_open) in covers {
            for escapes in [false, true] {
                let mut test = panel(1..=6);
                let (start, end) = (row(&mut test, 2), row(&mut test, 5));
                assert_eq!(lines(&drag(&mut test, start, end)).len(), 1);
                open(&mut test.app);
                test.frame(vec![]);
                assert!(test.app.row_drag.is_none(), "{what}");
                if escapes {
                    test.frame(vec![escape()]);
                    assert!(!is_open(&test.app), "Escape is for {what}");
                }
                test.frame(vec![button(end, false)]);
                assert_eq!(order(&test), (1..=6).collect::<Vec<_>>(), "{what}");
            }
        }
    }

    #[test]
    fn a_double_click_plays_one_song() {
        for open in BOTH {
            let mut test = open((1..=9).collect());
            let at = row(&mut test, 3);
            for pressed in [true, false, true, false, true, false] {
                test.frame(vec![Event::PointerMoved(at), button(at, pressed)]);
            }
            assert_eq!(test.app.queue_index, 2, "and so does a triple one");
            settled(&mut test);
            test.click(at);
            assert_eq!(test.app.queue_index, 4, "a later click counts");
        }
    }

    #[test]
    fn several_songs_are_removed_in_quick_clicks() {
        let mut test = panel(1..=9);
        let at = row(&mut test, 3);
        test.frame(vec![Event::PointerMoved(at)]);
        let x = test.frame(vec![]).texts(icons::X).into_iter().find(|x| (x.center().y - at.y).abs() < 20.0).unwrap().center();
        test.frame(vec![Event::PointerMoved(x)]);
        test.frame(vec![]);
        for _ in 0..3 {
            test.frame(vec![button(x, true)]);
            test.frame(vec![button(x, false)]);
            test.frame(vec![]);
        }
        assert_eq!(order(&test), [1, 2, 6, 7, 8, 9]);
    }

    #[test]
    fn a_drawer_that_closes_ends_the_drag() {
        let mut test = drawer(1..=6);
        let (start, end) = (row(&mut test, 2), row(&mut test, 5));
        drag(&mut test, start, end);
        test.app.drawer = None;
        assert!(lines(&test.frame(vec![])).is_empty(), "it still slides out");
        test.frame(vec![button(end, false)]);
        assert_eq!(order(&test), (1..=6).collect::<Vec<_>>());

        let mut test = panel(1..=6);
        let (start, end) = (row(&mut test, 2), row(&mut test, 5));
        drag(&mut test, start, end);
        test.app.queue_open = false;
        test.frame(vec![]);
        test.frame(vec![]);
        test.app.queue_open = true;
        test.frame(vec![button(end, false)]);
        assert_eq!(order(&test), (1..=6).collect::<Vec<_>>());
    }

    #[test]
    fn a_queue_that_changes_ends_the_drag() {
        type Change = (&'static str, fn(&mut TestApp));
        let changes: [Change; 5] = [
            ("the next song", |test| test.app.advance(false)),
            ("a song less", |test| test.app.queue_remove(5)),
            ("a song more", |test| test.app.queue_insert(song(9), false)),
            ("another order", |test| test.app.queue_move(4, 5)),
            ("another queue", |test| test.app.play_tracks((11..=16).map(song).collect(), 0, None)),
        ];
        for (what, change) in changes {
            // with the button let go in the very next frame, or later
            for later in [false, true] {
                let mut test = panel(1..=6);
                let (start, end) = (row(&mut test, 2), row(&mut test, 5));
                assert_eq!(lines(&drag(&mut test, start, end)).len(), 1);
                change(&mut test);
                let before = (order(&test), test.app.queue_index);
                if later {
                    test.frame(vec![]);
                    let drawn = test.frame(vec![Event::PointerMoved(end + vec2(0.0, 30.0))]);
                    assert!(lines(&drawn).is_empty(), "{what}");
                }
                test.frame(vec![button(end, false)]);
                assert_eq!((order(&test), test.app.queue_index), before, "{what}, later {later}");
            }
        }
    }

    #[test]
    fn a_press_is_not_for_the_song_that_moves_up() {
        for removes in [false, true] {
            for later in [false, true] {
                // the same song twice in a row
                for ids in [[1, 2, 3, 4, 5, 6], [1, 2, 3, 3, 3, 6]] {
                    let mut test = panel(ids);
                    let drawn = test.frame(vec![]);
                    let mut at = drawn.texts("Song 3")[0].center();
                    if removes {
                        test.frame(vec![Event::PointerMoved(at)]);
                        let drawn = test.frame(vec![]);
                        at = drawn.texts(icons::X).into_iter().find(|x| (x.center().y - at.y).abs() < 20.0).expect("a button that removes").center();
                    }
                    press(&mut test, at);
                    test.app.advance(false);
                    if later {
                        test.frame(vec![]);
                        test.frame(vec![]);
                    }
                    test.frame(vec![button(at, false)]);
                    test.frame(vec![]);
                    assert_eq!((test.app.queue_index, order(&test)), (1, ids.to_vec()), "removes {removes}, later {later}");
                }
            }
        }
    }

    #[test]
    fn a_finger_scrolls_the_list_and_drags_at_the_handle() {
        let touch = |phase, pos| Event::Touch { device_id: TouchDeviceId(0), id: TouchId(0), phase, pos, force: None };
        let mut test = panel(1..=60);
        let goes = |test: &mut TestApp, from: Pos2, to: Pos2| {
            test.frame(vec![touch(TouchPhase::Start, from), Event::PointerMoved(from), button(from, true)]);
            let moves = (1..=8).map(|step| from.lerp(to, step as f32 / 8.0));
            let drawn = moves.map(|pos| test.frame(vec![touch(TouchPhase::Move, pos), Event::PointerMoved(pos)])).last().unwrap();
            test.frame(vec![touch(TouchPhase::End, to), button(to, false), Event::PointerGone]);
            drawn
        };
        let (start, end) = (row(&mut test, 6), row(&mut test, 3));
        let drawn = goes(&mut test, start, end);
        assert!(lines(&drawn).is_empty());
        assert!((row(&mut test, 6).y - end.y).abs() < 10.0, "the finger takes the list along");
        settled(&mut test);
        assert_eq!((order(&test), test.app.queue_index), ((1..=60).collect(), 0));

        let drawn = test.frame(vec![]);
        let handles = drawn.texts(icons::DOTS_SIX_VERTICAL);
        assert!(handles.len() > 5, "a finger has no place before it touches");
        let (from, to) = (handles[2].center(), handles[5].center());
        assert_eq!(lines(&goes(&mut test, from, to)).len(), 1);
        assert_ne!(order(&test), (1..=60).collect::<Vec<_>>());
        assert_eq!(test.app.queue_index, 0);
    }

    #[test]
    fn the_handle_comes_with_the_mouse_and_plays_nothing() {
        let mut test = panel(1..=6);
        assert!(!test.frame(vec![]).contains(icons::DOTS_SIX_VERTICAL));
        let start = row(&mut test, 3);
        test.frame(vec![Event::PointerMoved(start)]);
        let drawn = test.frame(vec![]);
        let handle = only(&drawn, icons::DOTS_SIX_VERTICAL);
        assert!((handle.center().y - start.y).abs() < 20.0);
        let font = eframe::egui::FontId::proportional(16.0);
        assert!(test.ctx.fonts(|fonts| fonts.has_glyphs(&font, icons::DOTS_SIX_VERTICAL)));
        test.click(handle.center());
        assert_eq!(test.app.queue_index, 0);
        let end = pos2(handle.center().x, row(&mut test, 6).y);
        drag(&mut test, handle.center(), end);
        test.frame(vec![button(end + vec2(0.0, 40.0), false)]);
        assert_eq!(order(&test), [1, 2, 4, 5, 6, 3]);
    }

    #[test]
    fn the_mouse_does_not_take_the_list_along() {
        let mut test = panel(1..=60);
        let (start, end) = (row(&mut test, 6), row(&mut test, 3));
        drag(&mut test, start, end);
        test.app.queue_insert(song(99), false);
        for pos in [start, end, start, end] {
            test.frame(vec![Event::PointerMoved(pos)]);
        }
        test.frame(vec![button(end, false)]);
        settled(&mut test);
        assert_eq!(row(&mut test, 6).y, start.y);
    }

    #[test]
    fn the_list_scrolls_at_its_edges() {
        for open in BOTH {
            let mut test = open((1..=100).collect());
            let start = row(&mut test, 5);
            let drawn = drag(&mut test, start, pos2(start.x, 500.0));
            let rests = drawn.texts("Song 6");
            for _ in 0..10 {
                test.frame(vec![]);
            }
            assert_eq!(test.frame(vec![]).texts("Song 6"), rests, "in the middle nothing scrolls");

            let bottom = pos2(start.x, WINDOW.y);
            test.frame(vec![Event::PointerMoved(bottom)]);
            let place = |drawn: &Drawn| drawn.texts("Song 9")[0].center().y;
            let before = place(&test.frame(vec![]));
            let mut drawn = test.frame(vec![]);
            for _ in 0..7 {
                drawn = test.frame(vec![]);
            }
            assert!((before - place(&drawn) - 600.0 * 8.0 / 64.0).abs() < 2.0, "{} points in 8 frames", before - place(&drawn));
            for _ in 0..800 {
                test.frame(vec![]);
            }
            assert!(test.frame(vec![]).contains("Song 100"));
            test.frame(vec![button(bottom, false)]);
            assert_eq!(order(&test).last(), Some(&5));

            let last = row(&mut test, 5);
            drag(&mut test, last, pos2(start.x, 0.0));
            for _ in 0..800 {
                test.frame(vec![]);
            }
            test.frame(vec![button(pos2(start.x, 0.0), false)]);
            assert_eq!(order(&test)[..3], [1, 5, 2]);
        }
    }

    #[test]
    fn a_drag_at_rest_draws_nothing_anew() {
        let mut test = panel(1..=100);
        test.app.playing = false;
        settled(&mut test);
        let calm = test.frame(vec![]).repaint;
        assert!(!calm.is_zero());
        let start = row(&mut test, 5);
        drag(&mut test, start, pos2(start.x, 500.0));
        assert_eq!(settled(&mut test).repaint, calm);
        test.frame(vec![Event::PointerMoved(pos2(start.x, WINDOW.y))]);
        assert!(test.frame(vec![]).repaint.is_zero(), "while the list scrolls");
        test.frame(vec![Event::PointerMoved(pos2(start.x, 0.0))]);
        for _ in 0..200 {
            test.frame(vec![]);
        }
        assert_eq!(test.frame(vec![]).repaint, calm, "at its end there is nothing to scroll");
    }

    #[test]
    fn ten_thousand_songs_cost_no_more_than_a_hundred() {
        for open in BOTH {
            let [few, many] = [100, 10_000].map(|count| {
                let mut test = open((1..=count).collect());
                let before = allocations();
                for _ in 0..10 {
                    test.frame(vec![]);
                }
                let asked = allocations() - before;
                let widgets: usize = test.ctx.viewport(|window| window.prev_pass.widgets.layers().map(|(_, widgets)| widgets.len()).sum());
                (asked, widgets)
            });
            assert!(many.0 <= few.0 + few.0 / 10, "{few:?} allocations and widgets with 100 songs, {many:?} with 10000");
            assert_eq!(many.1, few.1);
        }
        let mut test = panel(1..=10_000);
        let at = row(&mut test, 5);
        test.frame(vec![Event::PointerMoved(at)]);
        test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -600_000.0), modifiers: Modifiers::NONE }]);
        for _ in 0..200 {
            test.frame(vec![]);
        }
        let last = row(&mut test, 10_000);
        test.click(last);
        assert_eq!(test.app.queue_index, 9_999);
    }

    /// The link beside "Playing from", and that text.
    fn playing_from(drawn: &Drawn, name: &str) -> Option<(Rect, Rect)> {
        let label = drawn.texts("Playing from").first().copied()?;
        let is_beside = |link: &Rect| (link.center().y - label.center().y).abs() < 6.0 && link.left() > label.right();
        Some((drawn.texts(name).into_iter().find(is_beside)?, label))
    }

    #[test]
    fn the_queue_names_the_list() {
        for open in BOTH {
            let mut test = open(vec![1, 2, 3]);
            assert!(!test.frame(vec![]).contains("Playing from"), "without a list");
            test.app.playing_from = Some("Evening".into());
            let drawn = settled(&mut test);
            let (link, label) = playing_from(&drawn, "Evening").expect("a link");
            let heading = only(&drawn, "Now playing");
            assert!(label.top() > heading.bottom() && (label.left() - heading.left()).abs() < 1.5, "{label:?} below {heading:?}");
            assert!(drawn.texts("Song 1").iter().any(|song| song.top() > label.bottom() && song.left() < link.right()), "over the song");
            test.click(link.center());
            assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some("Evening"));
            assert!(test.app.drawer.is_none() && test.app.sought.is_some());
        }
    }

    #[test]
    fn a_long_name_ends_where_the_queue_does() {
        let name = "Songs for a very long evening ".repeat(8);
        for (open, window) in BOTH.into_iter().flat_map(|open| [WINDOW, vec2(480.0, 600.0)].map(|window| (open, window))) {
            let mut test = open(vec![1, 2, 3]);
            test.window = window;
            (test.app.playing_from, test.app.playlists[1].title) = (Some("Evening".into()), name.clone());
            let drawn = settled(&mut test);
            let (link, _) = playing_from(&drawn, &name).expect("a link");
            let clear = only(&drawn, "Clear");
            assert!(link.width() > 100.0 && link.right() <= clear.right() + 1.0, "{window}: {link:?}, but Clear at {clear:?}");
            test.click(link.center());
            assert!(test.app.sought.is_some(), "{window}");
        }
    }

    #[test]
    fn nothing_in_the_queue_is_another_one_with_a_list() {
        for open in BOTH {
            let [without, with] = [None, Some("Evening")].map(|list| {
                let mut test = open(vec![1, 2, 3]);
                test.app.playing_from = list.map(Into::into);
                settled(&mut test);
                test.ctx.viewport(|view| view.prev_pass.widgets.layers().flat_map(|(_, all)| all).filter(|widget| widget.sense.senses_click()).map(|widget| widget.id).collect::<Vec<_>>())
            });
            assert!(without.len() > 3 && without.iter().all(|id| with.contains(id)), "{} of {} are left", without.iter().filter(|id| with.contains(id)).count(), without.len());
        }
    }
}
