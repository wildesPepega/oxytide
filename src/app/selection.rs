//! Several songs of the open list, picked for one action, and the bar above the list that has the actions.

use std::collections::{HashMap, HashSet};
use std::mem::take;

use eframe::egui::{self, pos2, vec2, FontId, Id, Rect, RichText, Sense, Ui, UiBuilder, WidgetInfo, WidgetType};

use super::playlist_edit::{add_to_playlist_menu, Chosen, Into, Songs};
use super::{list_rows, App, View, LIKED_UUID};
use crate::model::{ItemId, Song, Track};
use crate::theme::parts::Rows;
use crate::theme::{look, popup_look, with_look};
use crate::ui::{self, action_button, action_button_size, icons, pointer_on_hover};

/// Of an [`action_button`].
const LINE: f32 = 36.0;
const GAP: f32 = 4.0;
/// Between the bar and the first row.
const BELOW: f32 = 6.0;
const TEXT: f32 = 14.0;
/// The bar stays in view while the rows keep this share of the window's height.
const LEAST_ROWS: f32 = 0.4;

/// What a row is known by while the list changes around it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum RowKey {
    Entry(ItemId),
    /// Of a list whose entries have no ids. The first copy has 1.
    Copy { track_id: u64, nth: usize },
}

impl RowKey {
    pub fn of(track: &Track, nth: usize) -> Self {
        track.item_id.clone().map_or(Self::Copy { track_id: track.id, nth }, Self::Entry)
    }
}

/// The songs with their keys. `tracks` are in the order of the list or in any order it is shown in: copies of a song
/// keep theirs.
fn keyed<'a>(tracks: impl Iterator<Item = &'a Track>) -> impl Iterator<Item = (usize, RowKey, &'a Track)> {
    let mut nths: HashMap<u64, usize> = HashMap::new();
    tracks.map(move |track| {
        let nth = nths.entry(track.id).or_default();
        *nth += 1;
        (*nth, RowKey::of(track, *nth), track)
    })
}

pub(super) struct Selection {
    uuid: String,
    picked: HashSet<RowKey>,
    /// The row clicked last, where Shift+click starts.
    last: Option<RowKey>,
    /// What the bar takes up above the rows.
    height: f32,
}

impl Selection {
    pub fn has(&self, key: &RowKey) -> bool {
        self.picked.contains(key)
    }

    /// The songs have new ids.
    pub fn rename(&mut self, uuid: &str, ids: &HashMap<ItemId, ItemId>) {
        if self.uuid != uuid {
            return;
        }
        let new = |key: RowKey| match key {
            RowKey::Entry(id) => RowKey::Entry(ids.get(&id).cloned().unwrap_or(id)),
            copy @ RowKey::Copy { .. } => copy,
        };
        self.picked = take(&mut self.picked).into_iter().map(new).collect();
        self.last = self.last.take().map(new);
    }

    /// Lets go what is no longer in the list.
    fn follow(&mut self, tracks: &[Track]) {
        let (old, old_last) = (take(&mut self.picked), self.last.take());
        for (nth, key, track) in keyed(tracks.iter()) {
            // the ids of the entries may be new: a cache of an older version has none
            let copy = RowKey::Copy { track_id: track.id, nth };
            if old_last.as_ref().is_some_and(|last| *last == key || *last == copy) {
                self.last = Some(key.clone());
            }
            if old.contains(&key) || old.contains(&copy) {
                self.picked.insert(key);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Action {
    PlayNext,
    Queue,
    AddTo,
    Remove,
}

impl Action {
    const ALL: [Self; 4] = [Self::PlayNext, Self::Queue, Self::AddTo, Self::Remove];

    fn icon_and_name(self) -> (&'static str, &'static str) {
        match self {
            Self::PlayNext => (icons::QUEUE, "Play next"),
            Self::Queue => (icons::PLUS, "Add to queue"),
            Self::AddTo => (icons::LIST_PLUS, "Add to playlist"),
            Self::Remove => (icons::MINUS_CIRCLE, "Remove"),
        }
    }
}

/// What was clicked in the bar.
pub(super) enum Act {
    /// All songs shown, or none of them.
    Pick(bool),
    PlayNext,
    Queue,
    AddTo(Chosen),
    Remove,
    End,
}

/// Where the bar and its parts are.
pub(super) struct Bar {
    rect: Rect,
    /// The box and how many are picked.
    count: Rect,
    actions: Vec<(Action, Rect)>,
    close: Rect,
    pub is_stuck: bool,
}

impl Bar {
    /// `count` songs are in the list. The buttons keep their places whatever is picked of them.
    fn new(ui: &Ui, rows: Rows, top_left: egui::Pos2, width: f32, count: usize, owns: bool) -> Self {
        let widest = ui.painter().layout_no_wrap(text(count, count), FontId::proportional(TEXT), look().text).size().x;
        let for_count = text_left(rows) + widest;
        let sizes: Vec<(Action, f32)> = Action::ALL.into_iter().filter(|action| owns || *action != Action::Remove).map(|action| {
            let (icon, name) = action.icon_and_name();
            (action, action_button_size(ui, icon, name).x.min(width))
        }).collect();
        let for_actions: f32 = sizes.iter().map(|(_, size)| size + GAP).sum();
        let line = |n: usize, left: f32, size: f32| Rect::from_min_size(top_left + vec2(left, n as f32 * (LINE + BELOW)), vec2(size, LINE));
        let close = line(0, (width - LINE).max(0.0), LINE);
        let fits = for_count + for_actions + LINE <= width;
        let (mut n, mut left) = if fits { (0, width - LINE - for_actions) } else { (1, 0.0) };
        let mut actions = Vec::with_capacity(sizes.len());
        for (action, size) in sizes {
            if !fits && left > 0.0 && left + size > width {
                (n, left) = (n + 1, 0.0);
            }
            actions.push((action, line(n, left, size)));
            left += size + GAP;
        }
        let end = if fits { width - LINE - for_actions } else { width - LINE - GAP };
        let rect = Rect::from_min_size(top_left, vec2(width, n as f32 * (LINE + BELOW) + LINE));
        Self { rect, count: line(0, 0.0, end.max(0.0)), actions, close, is_stuck: false }
    }

    fn move_to(&mut self, top: f32) {
        let by = vec2(0.0, top - self.rect.top());
        for rect in [&mut self.rect, &mut self.count, &mut self.close].into_iter().chain(self.actions.iter_mut().map(|(_, rect)| rect)) {
            *rect = rect.translate(by);
        }
    }

    /// The rows are cut off here while it is stuck. A ground of its own would show as a block on a page that lets the
    /// window shine through.
    pub fn bottom(&self) -> f32 {
        self.rect.bottom() + BELOW
    }
}

fn text(picked: usize, hidden: usize) -> String {
    match (picked, hidden) {
        (0, _) => "Select songs".into(),
        (_, 0) => format!("{picked} selected"),
        _ => format!("{picked} selected, {hidden} not shown"),
    }
}

/// The middle of the box in a row, from its left edge.
fn box_middle(rows: Rows) -> f32 {
    match rows {
        Rows::Text => 24.0,
        Rows::Covers => 18.0,
    }
}

fn text_left(rows: Rows) -> f32 {
    box_middle(rows) + 20.0
}

/// In a row, in place of its number or its cover.
pub(super) fn paint_box(ui: &Ui, rows: Rows, row: Rect, is_picked: bool) {
    let center = pos2(row.left() + box_middle(rows), row.center().y);
    paint_mark(ui, center, if is_picked { icons::CHECK_SQUARE } else { icons::SQUARE });
}

fn paint_mark(ui: &Ui, center: egui::Pos2, icon: &str) {
    let l = look();
    let (family, color) = if icon == icons::SQUARE { (egui::FontFamily::Proportional, l.text_dim) } else { (ui::fill_family(), l.accent) };
    ui::paint_icon(ui.painter(), center, icon, 21.0, color, family);
}

/// A [`Ui`] for one part of the bar, known by its name alone.
fn part(ui: &Ui, name: impl std::hash::Hash, rect: Rect) -> Ui {
    let builder = UiBuilder::new().layer_id(ui.layer_id()).max_rect(rect).style(ui.style().clone());
    let mut part = Ui::new(ui.ctx().clone(), Id::new(("selection", name)), builder);
    part.set_clip_rect(ui.clip_rect());
    part.set_opacity(ui.opacity());
    part
}

impl App {
    /// Clicks on rows pick songs. They play none, and nothing in the list moves.
    pub(super) fn is_selecting(&self) -> bool {
        self.selection.is_some()
    }

    /// Whether a list of songs is what the user sees and can use.
    pub(super) fn has_list_in_view(&self) -> bool {
        let has_songs = self.open_playlist.as_ref().is_some_and(|open| !open.loading && !open.tracks.is_empty());
        has_songs && self.view == View::Playlists && !self.shows_detail() && self.drawer.is_none() && !self.has_wall()
    }

    /// The answer is whether there was one.
    pub(super) fn end_selection(&mut self) -> bool {
        let Some(selection) = self.selection.take() else { return false };
        self.page_grows = -selection.height;
        true
    }

    /// Another page than the one with this list is there.
    pub(super) fn leave_selection(&mut self, list: Option<&str>) {
        self.selection.take_if(|selection| Some(selection.uuid.as_str()) != list);
    }

    /// The songs of the open list have changed.
    pub(super) fn selection_follows(&mut self) {
        let Some((selection, open)) = self.selection.as_mut().zip(self.open_playlist.as_ref()) else { return };
        if selection.uuid != open.uuid {
            return;
        }
        selection.follow(&open.tracks);
        if open.tracks.is_empty() {
            self.selection = None;
        }
    }

    /// The picked songs and their places in the list, in the order of the sorting, also those that the filter hides.
    pub(super) fn selected(&self) -> Vec<(usize, Track)> {
        let Some((selection, open)) = self.selection.as_ref().zip(self.open_playlist.as_ref()) else { return Vec::new() };
        let rows = list_rows(&open.tracks, "", self.list_order, open.uuid == LIKED_UUID);
        let songs = keyed(rows.iter().map(|&place| &open.tracks[place]));
        rows.iter().zip(songs).filter(|(_, (_, key, _))| selection.has(key)).map(|(&place, (_, _, track))| (place, track.clone())).collect()
    }

    /// Without a song. The first row was drawn at `head`.
    fn start_selection(&mut self, ui: &Ui, head: f32, by_row: bool) {
        let Some(open) = &self.open_playlist else { return };
        let bar = Bar::new(ui, self.rows, ui.max_rect().min, ui.max_rect().width(), open.tracks.len(), self.can_remove(&open.uuid));
        let height = bar.rect.height() + BELOW;
        self.selection = Some(Selection { uuid: open.uuid.clone(), picked: HashSet::new(), last: None, height });
        self.sought = None;
        // else the button that was clicked stays, and the rows make room
        if by_row || head < ui.clip_rect().top() {
            self.page_grows = height;
        }
    }

    pub(super) fn toggle_selection(&mut self, ui: &Ui, head: f32) {
        if !self.end_selection() {
            self.start_selection(ui, head, false);
        } else if head >= ui.clip_rect().top() {
            self.page_grows = 0.0;
        }
    }

    /// Ctrl+A. `rows` are the places of the songs that are shown.
    pub(super) fn select_all(&mut self, ui: &Ui, rows: &[usize], head: f32) {
        if !self.is_selecting() {
            self.start_selection(ui, head, false);
        }
        self.pick_shown(rows, true);
    }

    /// A click on a row that does not play it.
    pub(super) fn select_row(&mut self, ui: &Ui, rows: &[usize], head: f32, row: usize, extends: bool) {
        if !self.is_selecting() {
            self.start_selection(ui, head, true);
        }
        self.pick_row(rows, row, extends);
    }

    /// `extends`: with all from the row clicked last.
    fn pick_row(&mut self, rows: &[usize], row: usize, extends: bool) {
        let Some((selection, open)) = self.selection.as_mut().zip(self.open_playlist.as_ref()) else { return };
        let mut keys: Vec<RowKey> = keyed(rows.iter().filter_map(|&place| open.tracks.get(place))).map(|(_, key, _)| key).collect();
        if row >= keys.len() {
            return;
        }
        let last = selection.last.take().filter(|_| extends).and_then(|last| keys.iter().position(|key| *key == last));
        selection.last = Some(keys[row].clone());
        if extends {
            let last = last.unwrap_or(row);
            selection.picked.extend(keys.drain(row.min(last)..=row.max(last)));
        } else if !selection.picked.remove(&keys[row]) {
            selection.picked.insert(keys.swap_remove(row));
        }
    }

    fn pick_shown(&mut self, rows: &[usize], is_picked: bool) {
        let Some((selection, open)) = self.selection.as_mut().zip(self.open_playlist.as_ref()) else { return };
        for (_, key, _) in keyed(rows.iter().filter_map(|&place| open.tracks.get(place))) {
            if is_picked {
                selection.picked.insert(key);
            } else {
                selection.picked.remove(&key);
            }
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn select_places(&mut self, places: &[usize]) {
        let Some(open) = self.open_playlist.as_ref().filter(|open| !open.tracks.is_empty()) else { return };
        let picked = keyed(open.tracks.iter()).enumerate().filter(|(place, _)| places.contains(place)).map(|(_, (_, key, _))| key).collect();
        self.selection = Some(Selection { uuid: open.uuid.clone(), picked, last: None, height: 0.0 });
    }

    fn can_remove(&self, uuid: &str) -> bool {
        uuid != LIKED_UUID && self.owns(uuid)
    }

    /// Takes the room for the bar. It stays at the top of the page when that is scrolled out of view.
    pub(super) fn place_bar(&mut self, ui: &mut Ui) -> Option<Bar> {
        let open = self.open_playlist.as_ref()?;
        self.selection.as_ref()?;
        let (count, owns) = (open.tracks.len(), self.can_remove(&open.uuid));
        let mut bar = Bar::new(ui, self.rows, ui.cursor().min, ui.available_width(), count, owns);
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        ui.allocate_space(vec2(bar.rect.width(), bar.rect.height() + BELOW));
        ui.spacing_mut().item_spacing.y = gap;
        self.selection.as_mut()?.height = bar.rect.height() + BELOW;
        let page = ui.clip_rect();
        let is_left = bar.rect.top() < page.top();
        if is_left && page.height() - bar.rect.height() - BELOW >= LEAST_ROWS * ui.ctx().screen_rect().height() {
            bar.move_to(page.top());
            bar.is_stuck = true;
        }
        Some(bar)
    }

    /// `shown` songs are in view or can be scrolled to, `picked` of them are picked.
    pub(super) fn selection_bar(&self, ui: &Ui, bar: &Bar, shown: usize, picked: usize) -> Option<Act> {
        let (l, all) = (look(), self.selection.as_ref()?.picked.len());
        let mut act = None;

        let is_all = shown > 0 && picked == shown;
        let count = part(ui, "count", bar.count);
        let label = text(all, all.saturating_sub(picked));
        let left = bar.count.left() + text_left(self.rows);
        let job = egui::text::LayoutJob::simple_singleline(label.clone(), FontId::proportional(TEXT), l.text);
        let galley = egui::WidgetText::from(job).into_galley(&count, Some(egui::TextWrapMode::Truncate), (bar.count.right() - left).max(0.0), egui::TextStyle::Body);
        let place = Rect::from_min_max(bar.count.min, pos2(left + galley.size().x, bar.count.bottom()));
        let resp = count.interact(place, count.id().with("box"), Sense::click());
        pointer_on_hover(&resp);
        resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, is_all, &label));
        ui::focus_ring(&count, &resp, l.round(10.0));
        let mark = if is_all { icons::CHECK_SQUARE } else if picked > 0 { icons::MINUS_SQUARE } else { icons::SQUARE };
        paint_mark(&count, pos2(bar.count.left() + box_middle(self.rows), bar.count.center().y), mark);
        count.painter().galley(pos2(left, bar.count.center().y - galley.size().y / 2.0), galley, l.text);
        if resp.on_hover_text(if is_all { "Select none" } else { "Select all songs shown" }).clicked() {
            act = Some(Act::Pick(!is_all));
        }

        for &(action, rect) in &bar.actions {
            let mut ui = part(ui, action, rect);
            if all == 0 {
                ui.disable();
            }
            let (icon, name) = action.icon_and_name();
            let resp = action_button(&mut ui, icon, name, false);
            let is_clicked = resp.clicked();
            match action {
                Action::PlayNext if is_clicked => act = Some(Act::PlayNext),
                Action::Queue if is_clicked => act = Some(Act::Queue),
                Action::Remove if is_clicked => act = Some(Act::Remove),
                Action::AddTo => {
                    let popup = ui.id().with("menu");
                    if is_clicked {
                        ui.memory_mut(|memory| memory.toggle_popup(popup));
                    }
                    let without = self.selection.as_ref().map(|selection| selection.uuid.as_str());
                    let menu = |ui: &mut Ui| with_look(popup_look(), || add_to_playlist_menu(ui, &self.playlists, without));
                    let chosen = egui::popup_below_widget(&ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClick, menu);
                    act = chosen.flatten().map(Act::AddTo).or(act);
                }
                _ => {}
            }
        }

        let mut ui = part(ui, "close", bar.close);
        let close = ui.add_sized(bar.close.size(), egui::Button::new(RichText::new(icons::X).size(15.0).color(l.text_dim)).frame(false));
        pointer_on_hover(&close);
        if close.on_hover_text("Stop selecting").clicked() {
            act = Some(Act::End);
        }
        act
    }

    /// The selection ends if this was done.
    pub(super) fn act_on_selection(&mut self, act: Act, rows: &[usize]) {
        let songs = match act {
            Act::Pick(is_picked) => return self.pick_shown(rows, is_picked),
            Act::End => {
                self.end_selection();
                return;
            }
            Act::PlayNext | Act::Queue | Act::AddTo(_) | Act::Remove => self.selected(),
        };
        if songs.is_empty() {
            return;
        }
        let to_add = |songs: &[(usize, Track)]| songs.iter().map(|(_, song)| Song::from(song)).collect();
        let is_done = match act {
            Act::PlayNext | Act::Queue if self.in_jam() && self.jam_room_for(songs.len()) == 0 => false,
            Act::PlayNext | Act::Queue => {
                let is_next = matches!(act, Act::PlayNext);
                // First, because a jam may have something to say about it.
                self.toast(if is_next { "Playing next" } else { "Added to queue" }.into());
                let songs = songs.into_iter().map(|(_, song)| song).collect();
                if is_next {
                    self.queue_next(songs);
                } else {
                    if let Some(open) = &self.open_playlist {
                        self.note_list(&open.as_playlist());
                    }
                    self.queue_all(songs, self.open_playlist.as_ref().map(|open| open.uuid.clone()));
                }
                true
            }
            Act::AddTo(Chosen::New) => {
                self.ask_for_new_playlist(String::new(), Songs::Selected(to_add(&songs)));
                false
            }
            Act::AddTo(Chosen::Existing { uuid, title }) => self.add_songs(to_add(&songs), Into::Existing { uuid, title }),
            Act::Remove => {
                let before = self.open_playlist.as_ref().map(|open| open.tracks.clone()).unwrap_or_default();
                let is_done = self.remove_from_playlist(&songs.iter().map(|(place, _)| *place).collect::<Vec<_>>());
                if is_done {
                    self.keep_place(&before);
                }
                is_done
            }
            Act::Pick(_) | Act::End => false,
        };
        if is_done {
            self.end_selection();
        }
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Vec2};

    use super::*;
    use crate::app::jam::tests::in_jam;
    use crate::app::pieces::tests::{flood, WINDOW};
    use crate::app::test_app::{allocations, song, Drawn, TestApp};
    use crate::app::ListSort;
    use crate::jam::room::Op;
    use crate::net::{Cmd, Ev};
    use crate::theme::files::FLOOD;

    const SMALL: Vec2 = vec2(480.0, 300.0);
    type Change = fn(&mut App);
    type State = fn(&App) -> bool;

    const ACTIONS: [&str; 4] = ["Play next", "Add to queue", "Add to playlist", "Remove"];

    fn settled(test: &mut TestApp) -> Drawn {
        for _ in 0..10 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    /// The songs as entries of a playlist.
    fn entries(ids: &[u64]) -> Vec<Track> {
        ids.iter().enumerate().map(|(n, id)| Track { item_id: Some(format!("entry {n}").as_str().into()), ..song(*id) }).collect()
    }

    fn shows(mut test: TestApp, songs: Vec<Track>) -> TestApp {
        test.open_songs(0);
        *test.songs() = songs;
        settled(&mut test);
        test
    }

    fn with(ids: &[u64]) -> TestApp {
        shows(TestApp::new(WINDOW), entries(ids))
    }

    fn in_theme(theme: &str, window: Vec2) -> TestApp {
        if theme == FLOOD { flood(window) } else { TestApp::new(window) }
    }

    #[track_caller]
    fn place(test: &mut TestApp, text: &str) -> Pos2 {
        settled(test).texts(text).first().unwrap_or_else(|| panic!("there is no \"{text}\"")).center()
    }

    /// A click on the title of the song.
    #[track_caller]
    fn click(test: &mut TestApp, title: &str) {
        let place = place(test, title);
        test.click(place);
        settled(test);
    }

    #[track_caller]
    fn click_with(test: &mut TestApp, modifiers: Modifiers, title: &str) {
        let place = place(test, title);
        test.modifiers = modifiers;
        test.click(place);
        test.modifiers = Modifiers::NONE;
        settled(test);
    }

    /// A button of the bar or of the toolbar.
    #[track_caller]
    fn choose(test: &mut TestApp, label: &str) {
        let place = settled(test).containing(label).last().unwrap_or_else(|| panic!("there is no \"{label}\"")).center();
        test.click(place);
        settled(test);
    }

    fn key(test: &mut TestApp, key: Key, modifiers: Modifiers) {
        test.modifiers = modifiers;
        test.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        test.modifiers = Modifiers::NONE;
        test.frame(vec![Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers }]);
        settled(test);
    }

    fn escape(test: &mut TestApp) {
        key(test, Key::Escape, Modifiers::NONE);
    }

    fn select_all(test: &mut TestApp) {
        key(test, Key::A, Modifiers::COMMAND);
    }

    fn part_at(test: &TestApp, name: impl std::hash::Hash, of: &str) -> Rect {
        let id = Id::new(("selection", name));
        test.ctx.read_response(if of.is_empty() { id } else { id.with(of) }).expect("a bar").rect
    }

    /// The box in the bar.
    fn click_box(test: &mut TestApp) {
        let place = part_at(test, "count", "box").left_center() + vec2(24.0, 0.0);
        test.click(place);
        settled(test);
    }

    /// The picked songs, in the order of the sorting.
    fn picked(test: &TestApp) -> Vec<u64> {
        test.app.selected().iter().map(|(_, song)| song.id).collect()
    }

    fn places(test: &TestApp) -> Vec<usize> {
        test.app.selected().iter().map(|(place, _)| *place).collect()
    }

    fn queue(test: &TestApp) -> Vec<u64> {
        test.app.queue.iter().map(|song| song.id).collect()
    }

    fn page(test: &TestApp) -> Vec<u64> {
        test.app.open_playlist.as_ref().unwrap().tracks.iter().map(|song| song.id).collect()
    }

    fn message(test: &TestApp) -> &str {
        test.app.toast.as_ref().map_or("", |(text, _)| text)
    }

    fn arrives(test: &mut TestApp, uuid: &str, tracks: Vec<Track>) {
        test.events.send(Ev::PlaylistTracks { uuid: uuid.into(), tracks, stamp: None, whole: true, missing: Vec::new(), asked: u64::MAX }).unwrap();
        settled(test);
    }

    /// Songs that were sent to a playlist, a new one without an id.
    fn added(test: &mut TestApp) -> Vec<(String, Vec<Song>)> {
        let sent = std::iter::from_fn(|| test.commands.try_recv().ok());
        sent.filter_map(|cmd| match cmd {
            Cmd::ImportCreate { title, songs } => Some((format!("new {title}"), songs)),
            Cmd::AddToPlaylist { uuid, songs, .. } => Some((uuid, songs)),
            _ => None,
        })
        .collect()
    }

    fn scroll(test: &mut TestApp, up: f32) -> Drawn {
        let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, up), modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(test.window.to_pos2() / 2.0), wheel]);
        for _ in 0..40 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    #[test]
    fn a_click_on_the_toolbar_counts_whatever_comes_beside_it() {
        for label in ["Select", "Sort"] {
            let mut test = with(&[1, 2, 3]);
            let at = place(&mut test, label);
            let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved(at)]);
            test.frame(vec![button(true)]);
            // with a button that clears it
            test.app.list_filter = "song".into();
            test.frame(vec![]);
            test.frame(vec![button(false)]);
            let drawn = settled(&mut test);
            assert_eq!((test.app.is_selecting(), drawn.contains("Length")), (label == "Select", label == "Sort"), "{label}");
        }
    }

    #[test]
    fn a_click_picks_and_plays_nothing() {
        for theme in ["Glass", FLOOD] {
            let mut test = shows(in_theme(theme, WINDOW), entries(&[5, 6, 7, 8]));
            let before = queue(&test);
            choose(&mut test, "Select");
            assert!(test.app.is_selecting() && settled(&mut test).contains("Select songs"), "{theme}");
            click(&mut test, "Song 6");
            click(&mut test, "Artist 7");
            assert_eq!(picked(&test), [6, 7], "{theme}");
            assert!(settled(&mut test).contains("2 selected"), "{theme}");
            click(&mut test, "Song 6");
            assert_eq!(picked(&test), [7], "{theme}: let go");
            assert_eq!(queue(&test), before, "{theme}");
            assert!(test.app.open_playlist.is_some(), "{theme}: the name opens no page");

            let drawn = settled(&mut test);
            let row = drawn.texts("Song 8")[0].center().y;
            let length = drawn.texts("3:20").into_iter().find(|rect| (rect.center().y - row).abs() < 12.0).expect("a length");
            let right = if theme == FLOOD { length.right() } else { length.right() + 14.0 };
            test.click(Pos2::new(right - 92.0, row));
            settled(&mut test);
            assert!(test.app.liked_ids.contains(&8), "{theme}: the heart likes");
            assert_eq!(picked(&test), [7], "{theme}");

            choose(&mut test, "Select");
            click(&mut test, "Song 6");
            assert_eq!(queue(&test), [5, 6, 7, 8], "{theme}: without a selection it plays");
        }
    }

    #[test]
    fn the_song_under_the_pointer_is_not_loaded() {
        let mut test = with(&[5, 6, 7]);
        let row = place(&mut test, "Song 6");
        test.frame(vec![Event::PointerMoved(row)]);
        settled(&mut test);
        assert_eq!(test.app.hover.map(|(id, _)| id), Some(6), "a click would play it");
        select_all(&mut test);
        assert!(test.app.hover.is_none(), "a click would let it go");
    }

    #[test]
    fn ctrl_and_shift_start_a_selection() {
        for modifiers in [Modifiers::COMMAND, Modifiers::SHIFT] {
            let mut test = with(&[5, 6, 7, 8, 9]);
            let before = queue(&test);
            click_with(&mut test, modifiers, "Song 7");
            assert_eq!((picked(&test), queue(&test)), (vec![7], before), "{modifiers:?}: nothing plays");
            // from there, in both ways
            click_with(&mut test, Modifiers::SHIFT, "Song 9");
            assert_eq!(picked(&test), [7, 8, 9]);
            click_with(&mut test, Modifiers::SHIFT, "Song 8");
            assert_eq!(picked(&test), [7, 8, 9], "a range lets nothing go");
            click_with(&mut test, Modifiers::SHIFT, "Song 5");
            assert_eq!(picked(&test), [5, 6, 7, 8, 9]);
            click_with(&mut test, Modifiers::COMMAND, "Song 6");
            assert_eq!(picked(&test), [5, 7, 8, 9]);
        }
    }

    #[test]
    fn a_range_follows_what_is_shown() {
        let mut test = with(&(1..=12).collect::<Vec<_>>());
        test.app.list_order = ListSort::Title.into();
        click_with(&mut test, Modifiers::COMMAND, "Song 1");
        click_with(&mut test, Modifiers::SHIFT, "Song 2");
        assert_eq!(picked(&test), [1, 10, 11, 12, 2]);
        escape(&mut test);
        // the row clicked last is hidden
        test.app.list_order = ListSort::Original.into();
        click_with(&mut test, Modifiers::COMMAND, "Song 3");
        test.app.list_filter = "song 1".into();
        click_with(&mut test, Modifiers::SHIFT, "Song 11");
        assert_eq!(picked(&test), [3, 11]);
    }

    #[test]
    fn the_second_copy_of_a_song_is_its_own() {
        for has_ids in [true, false] {
            let mut songs = entries(&[5, 6, 5, 7]);
            if !has_ids {
                songs.iter_mut().for_each(|song| song.item_id = None);
            }
            let mut test = shows(TestApp::new(WINDOW), songs);
            choose(&mut test, "Select");
            let second = settled(&mut test).texts("Song 5")[1].center();
            test.click(second);
            assert_eq!(places(&test), [2], "ids: {has_ids}");
            test.app.list_order = ListSort::Title.into();
            settled(&mut test);
            assert_eq!(places(&test), [2], "ids: {has_ids}, sorted");
            let second = settled(&mut test).texts("Song 5")[1].center();
            test.click(second);
            assert_eq!(places(&test), [0_usize; 0], "ids: {has_ids}: the same row");
        }
    }

    #[test]
    fn all_and_none() {
        let mut test = with(&(1..=12).collect::<Vec<_>>());
        choose(&mut test, "Select");
        click(&mut test, "Song 3");
        test.app.list_filter = "song 1".into();
        settled(&mut test);
        click_box(&mut test);
        assert_eq!(picked(&test), [1, 3, 10, 11, 12], "those shown, and the one before");
        click_box(&mut test);
        assert_eq!(picked(&test), [3], "none of those shown");
        click(&mut test, "Song 11");
        click_box(&mut test);
        assert_eq!(picked(&test), [1, 3, 10, 11, 12], "some become all");
        escape(&mut test);
        select_all(&mut test);
        assert_eq!(picked(&test), [1, 10, 11, 12], "it starts a selection too");

        let field = place(&mut test, "song 1");
        test.click(field);
        select_all(&mut test);
        test.frame(vec![Event::Text("9".into())]);
        assert_eq!(test.app.list_filter, "9", "in the field it is about the text");
        assert_eq!(picked(&test), [1, 10, 11, 12]);
        // where the list cannot be seen, nothing is picked
        let mut test = with(&[5, 6]);
        test.app.now_open = true;
        settled(&mut test);
        select_all(&mut test);
        test.app.now_open = false;
        settled(&mut test);
        assert!(!test.app.is_selecting());
    }

    #[test]
    fn hidden_songs_stay_picked() {
        let mut test = with(&[1, 2, 3, 11, 12]);
        for id in ["Song 2", "Song 3", "Song 11"] {
            click_with(&mut test, Modifiers::COMMAND, id);
        }
        assert!(settled(&mut test).contains("3 selected"));
        test.app.list_filter = "song 1".into();
        assert!(settled(&mut test).contains("3 selected, 2 not shown"));
        test.app.list_filter = "nothing".into();
        assert!(settled(&mut test).contains("3 selected, 3 not shown"), "also without a row");
        choose(&mut test, "Add to queue");
        assert_eq!(queue(&test), [1, 2, 3, 4, 2, 3, 11]);
        assert!(!test.app.is_selecting());
    }

    #[test]
    fn each_action_uses_the_shown_order() {
        for (n, action) in ACTIONS.into_iter().enumerate() {
            let mut test = with(&[1, 2, 10, 11]);
            test.songs()[2].is_video = true;
            test.app.list_order = ListSort::Title.into();
            for id in ["Song 2", "Song 10", "Song 1"] {
                click_with(&mut test, Modifiers::COMMAND, id);
            }
            while test.commands.try_recv().is_ok() {}
            choose(&mut test, action);
            match n {
                0 => assert_eq!((queue(&test), message(&test)), (vec![1, 2, 1, 10, 2, 3, 4], "Playing next")),
                1 => assert_eq!((queue(&test), message(&test)), (vec![1, 2, 3, 4, 1, 10, 2], "Added to queue")),
                2 => {
                    assert!(test.app.is_selecting(), "nothing is chosen yet");
                    choose(&mut test, "Evening");
                    let song = |id| Song { id, is_video: id == 10 };
                    assert_eq!(added(&mut test), [("Evening".into(), vec![song(1), song(10), song(2)])]);
                }
                _ => {
                    assert_eq!(page(&test), [11]);
                    let sent = std::iter::from_fn(|| test.commands.try_recv().ok()).find_map(|cmd| if let Cmd::RemoveFromPlaylist { entries, .. } = cmd { Some(entries.len()) } else { None });
                    assert_eq!(sent, Some(3));
                }
            }
            assert!(!test.app.is_selecting(), "{action} ends it");
            assert!(!settled(&mut test).contains("selected"), "{action}");
        }
    }

    #[test]
    fn the_songs_start_a_new_playlist() {
        let mut test = with(&[5, 6, 7]);
        let opens = |test: &mut TestApp| {
            choose(test, "Add to playlist");
            choose(test, "New playlist…");
        };
        select_all(&mut test);
        while test.commands.try_recv().is_ok() {}
        opens(&mut test);
        assert!(settled(&mut test).contains("Playlist name"), "the field is empty");
        escape(&mut test);
        assert!(test.app.dialog.is_none());
        assert_eq!(picked(&test), [5, 6, 7], "nothing was done");
        opens(&mut test);
        test.frame(vec![Event::Text("Mine".into())]);
        choose(&mut test, "Create");
        assert_eq!(added(&mut test), [("new Mine".into(), [5, 6, 7].map(|id| Song::from(&song(id))).to_vec())]);
        assert!(!test.app.is_selecting());
        // the one of a row is about that song alone
        select_all(&mut test);
        let row = place(&mut test, "Song 6");
        test.press(row, PointerButton::Secondary);
        let menu = place(&mut test, &format!("{}  Add to playlist", icons::LIST_PLUS));
        test.frame(vec![Event::PointerMoved(menu)]);
        choose(&mut test, "New playlist…");
        test.frame(vec![Event::Text("One".into())]);
        choose(&mut test, "Create");
        assert_eq!(added(&mut test), [("new One".into(), vec![Song::from(&song(6))])]);
        assert_eq!(picked(&test), [5, 6, 7]);
    }

    #[test]
    fn the_open_playlist_is_not_offered() {
        let mut test = with(&[5, 6]);
        select_all(&mut test);
        let names = |test: &mut TestApp| ["Morning", "Evening"].map(|name| settled(test).texts(name).len());
        let [morning, evening] = names(&mut test);
        choose(&mut test, "Add to playlist");
        assert_eq!(names(&mut test), [morning, evening + 1]);
    }

    #[test]
    fn what_is_not_done_ends_nothing() {
        let selected = || {
            let mut test = with(&[5, 6, 7]);
            click_with(&mut test, Modifiers::COMMAND, "Song 6");
            while test.commands.try_recv().is_ok() {}
            test
        };
        let full = |test: &mut TestApp| while test.app.net.send(Cmd::CheckPlaylists) {};
        for is_offline in [true, false] {
            for actions in [&["Add to playlist", "Evening"][..], &["Remove"]] {
                let mut test = selected();
                test.app.offline = is_offline;
                for action in actions {
                    full(&mut test);
                    choose(&mut test, action);
                }
                assert_eq!((picked(&test), page(&test)), (vec![6], vec![5, 6, 7]), "{actions:?}, offline: {is_offline}");
                assert!(!message(&test).is_empty(), "{actions:?}, offline: {is_offline}: it says why");
            }
        }
        // a jam that has no room
        let (test, mut ops) = in_jam(crate::jam::room::MAX_QUEUE as u32);
        let mut test = shows(test, entries(&[5, 6, 7]));
        ops();
        for action in ["Play next", "Add to queue"] {
            select_all(&mut test);
            choose(&mut test, action);
            assert_eq!((picked(&test), ops().len()), (vec![5, 6, 7], 0), "{action}");
            assert!(message(&test).contains("full"), "{}", message(&test));
        }
    }

    #[test]
    fn play_next_is_one_step() {
        for shuffle in [false, true] {
            let mut test = with(&[5, 6, 7]);
            test.app.cfg.shuffle = shuffle;
            test.app.shuffle_changed();
            let before = (queue(&test), test.app.shuffle_order.clone());
            select_all(&mut test);
            choose(&mut test, "Play next");
            let next: Vec<u64> = (0..3).filter_map(|n| test.app.song_at(test.app.place() + 1 + n)).map(|(_, song)| song.id).collect();
            assert_eq!((next, test.app.queue.len()), (vec![5, 6, 7], 7), "shuffle: {shuffle}");
            assert_eq!(test.app.current.as_ref().map(|song| song.id), Some(2));
            key(&mut test, Key::Z, Modifiers::COMMAND);
            assert_eq!((queue(&test), test.app.shuffle_order.clone()), before, "shuffle: {shuffle}");
        }
        let (test, mut ops) = in_jam(4);
        let mut test = shows(test, entries(&[5, 6, 7]));
        ops();
        select_all(&mut test);
        choose(&mut test, "Play next");
        let sent = ops();
        let [Op::Add { entries, .. }] = &sent[..] else { panic!("{sent:?}") };
        assert_eq!(entries.len(), 3, "in one");
        assert!(!test.app.is_selecting());
    }

    #[test]
    fn without_a_queue_the_songs_play() {
        for ids in [&[5, 6, 7][..], &[6]] {
            for action in ["Play next", "Add to queue"] {
                let mut test = with(ids);
                test.app.queue.clear();
                test.app.current = None;
                select_all(&mut test);
                choose(&mut test, action);
                assert_eq!((queue(&test), test.app.current.as_ref().map(|song| song.id)), (ids.to_vec(), Some(ids[0])), "{action}");
            }
        }
    }

    #[test]
    fn only_own_playlists_remove() {
        for (uuid, removes) in [("Morning", true), ("someone", false), ("album:22", false), ("mix:1", false), (LIKED_UUID, false)] {
            let mut test = with(&[5, 6]);
            test.app.open_playlist.as_mut().unwrap().uuid = uuid.into();
            settled(&mut test);
            select_all(&mut test);
            let drawn = settled(&mut test);
            assert_eq!(drawn.contains("Remove"), removes, "{uuid}");
            assert!(ACTIONS[..3].iter().all(|action| drawn.contains(action)), "{uuid}");
        }
    }

    #[test]
    fn without_a_song_the_actions_do_nothing() {
        let mut test = with(&[5, 6]);
        choose(&mut test, "Select");
        let before = queue(&test);
        for action in ACTIONS {
            choose(&mut test, action);
            assert!(!settled(&mut test).contains("New playlist…"), "{action}");
        }
        assert_eq!((queue(&test), page(&test), message(&test)), (before, vec![5, 6], ""));
        assert!(test.app.is_selecting());
    }

    #[test]
    fn what_is_gone_leaves_the_selection() {
        let mut test = with(&[1, 2, 1, 3]);
        select_all(&mut test);
        click(&mut test, "Song 3");
        let mut songs = entries(&[1, 2, 1, 3]);
        songs.remove(0);
        songs.push(Track { item_id: Some("another".into()), ..song(9) });
        arrives(&mut test, "Morning", songs);
        assert_eq!((page(&test), places(&test)), (vec![2, 1, 3, 9], vec![0, 1]), "the first copy is gone, the second is not");
        assert!(settled(&mut test).contains("2 selected"));
        // the menu of a row
        let row = place(&mut test, "Song 2");
        test.press(row, PointerButton::Secondary);
        choose(&mut test, "Remove from this playlist");
        assert_eq!((page(&test), places(&test)), (vec![1, 3, 9], vec![0]));
        assert!(settled(&mut test).contains("1 selected"));

        // a list without ids, and the same one with ids: an older version had not kept them
        let mut test = with(&[]);
        *test.songs() = [1, 2, 1].map(song).to_vec();
        let second = settled(&mut test).texts("Song 1")[1].center();
        test.modifiers = Modifiers::COMMAND;
        test.click(second);
        test.modifiers = Modifiers::NONE;
        arrives(&mut test, "Morning", entries(&[1, 2, 1]));
        assert_eq!(places(&test), [2]);
        arrives(&mut test, "Morning", entries(&[]));
        assert!(!test.app.is_selecting());
    }

    #[test]
    fn songs_with_new_ids_stay_picked() {
        let mut test = with(&[1, 2, 3, 4]);
        click_with(&mut test, Modifiers::COMMAND, "Song 2");
        let ids = || vec![("entry 1".into(), "new".into())];
        test.events.send(Ev::PutBack { uuid: "Evening".into(), ids: ids() }).unwrap();
        settled(&mut test);
        assert_eq!(picked(&test), [2]);
        test.events.send(Ev::PutBack { uuid: "Morning".into(), ids: ids() }).unwrap();
        settled(&mut test);
        assert_eq!(picked(&test), [2]);
        click_with(&mut test, Modifiers::SHIFT, "Song 4");
        assert_eq!(picked(&test), [2, 3, 4], "a range starts there as before");
    }

    #[test]
    fn leaving_the_page_ends_it() {
        let ways: [(&str, Change); 4] = [
            ("home", App::go_home),
            ("search", App::go_search),
            ("an artist", |app| app.open_artist(7, None)),
            ("another list", |app| app.open_playlist_from(&app.playlists[1].clone())),
        ];
        for (what, leave) in ways {
            let mut test = with(&[5, 6]);
            select_all(&mut test);
            leave(&mut test.app);
            settled(&mut test);
            assert!(!test.app.is_selecting(), "{what}");
            test.app.go_back();
            settled(&mut test);
            assert_eq!(page(&test), [5, 6]);
            assert!(!test.app.is_selecting(), "{what}, and back");
        }
    }

    #[test]
    fn escape_ends_only_the_selection() {
        let mut test = with(&[5, 6]);
        select_all(&mut test);
        // what lies over the list goes first
        let covers: [(&str, Change, State); 3] = [
            ("the player", |app| app.now_open = true, |app| app.now_open),
            ("the wall", |app| app.open_wall(crate::app::pieces::WallKind::Playlists), App::has_wall),
            ("the profile menu", |app| app.profile_menu_open = true, |app| app.profile_menu_open),
        ];
        for (what, open, is_open) in covers {
            open(&mut test.app);
            settled(&mut test);
            assert!(is_open(&test.app), "{what}");
            escape(&mut test);
            assert!(!is_open(&test.app) && test.app.is_selecting(), "{what}");
        }
        let row = place(&mut test, "Song 6");
        test.press(row, PointerButton::Secondary);
        assert!(settled(&mut test).contains("Add to Liked Songs"));
        escape(&mut test);
        assert!(!settled(&mut test).contains("Add to Liked Songs") && test.app.is_selecting(), "the menu of a row");
        for menu in ["Add to playlist", "Sort"] {
            choose(&mut test, menu);
            assert!(test.ctx.memory(|memory| memory.any_popup_open()), "{menu}");
            escape(&mut test);
            assert!(!test.ctx.memory(|memory| memory.any_popup_open()) && test.app.is_selecting(), "{menu}");
        }
        let history = test.app.history.len();
        escape(&mut test);
        assert!(!test.app.is_selecting());
        assert!(test.app.open_playlist.is_some() && test.app.history.len() == history, "the page stays");
        choose(&mut test, "Select");
        let close = part_at(&test, "close", "").center();
        test.click(close);
        assert!(!test.app.is_selecting(), "the cross");
    }

    #[test]
    fn the_bar_stays_in_view() {
        for theme in ["Glass", FLOOD] {
            let mut test = shows(in_theme(theme, WINDOW), entries(&(5..=80).collect::<Vec<_>>()));
            choose(&mut test, "Select");
            click(&mut test, "Song 6");
            let drawn = scroll(&mut test, -1200.0);
            assert!(!drawn.contains("Filter songs"), "{theme}");
            let bar = drawn.containing("1 selected, ").len() + drawn.texts("1 selected").len();
            assert_eq!(bar, 1, "{theme}");
            // no row is drawn below it, and a click beside its buttons picks none
            let count = part_at(&test, "count", "box");
            let bottom = part_at(&test, Action::Remove, "").bottom();
            let row = (5..=80).find_map(|id| drawn.texts(&format!("Song {id}")).first().copied()).expect("a row");
            assert!(row.bottom() > bottom, "{theme}");
            test.click(count.right_center() + vec2(30.0, 0.0));
            settled(&mut test);
            assert_eq!(picked(&test), [6], "{theme}");
            click_box(&mut test);
            assert_eq!(picked(&test).len(), 76, "{theme}: its box works");
            choose(&mut test, "Add to queue");
            assert_eq!(test.app.queue.len(), 80, "{theme}: and its buttons");
        }
    }

    #[test]
    fn a_small_window_keeps_its_list() {
        for theme in ["Glass", FLOOD] {
            let mut test = shows(in_theme(theme, SMALL), entries(&(5..=80).collect::<Vec<_>>()));
            select_all(&mut test);
            let drawn = scroll(&mut test, -1500.0);
            assert!(!drawn.contains("selected"), "{theme}: it does not stick");
            let rows: Vec<String> = (5..=80).map(|id| format!("Song {id}")).filter(|name| !drawn.texts(name).is_empty()).collect();
            assert!(!rows.is_empty(), "{theme}");
            click(&mut test, &rows[0]);
            assert_eq!(picked(&test).len(), 75, "{theme}");
            // all of the bar can be reached
            scroll(&mut test, 5000.0);
            let mut seen = [false; 4];
            for _ in 0..30 {
                let drawn = scroll(&mut test, -30.0);
                let window = Rect::from_min_size(Pos2::ZERO, SMALL);
                for (seen, action) in seen.iter_mut().zip(ACTIONS) {
                    *seen |= drawn.containing(action).iter().any(|rect| window.contains_rect(*rect));
                }
            }
            assert_eq!(seen, [true; 4], "{theme}");
        }
    }

    #[test]
    fn the_rows_stay_when_the_bar_comes_and_goes() {
        for (theme, scrolled) in [("Glass", 0.0), ("Glass", -900.0), (FLOOD, -900.0)] {
            let mut test = shows(in_theme(theme, WINDOW), entries(&(5..=80).collect::<Vec<_>>()));
            let drawn = scroll(&mut test, scrolled);
            let name = (5..=80).map(|id| format!("Song {id}")).filter(|name| !drawn.texts(name).is_empty()).nth(3).unwrap();
            let before = place(&mut test, &name);
            test.modifiers = Modifiers::COMMAND;
            for event in [Event::PointerMoved(before), press(before, true), press(before, false)] {
                test.frame(vec![event]);
            }
            test.modifiers = Modifiers::NONE;
            for frame in 0..5 {
                let now = test.frame(vec![]).texts(&name)[0].center();
                assert!((now.y - before.y).abs() < 1.0, "{theme}, {scrolled}, frame {frame}: {before:?} {now:?}");
            }
            assert_eq!(picked(&test).len(), 1);
            escape(&mut test);
            let now = place(&mut test, &name);
            assert!((now.y - before.y).abs() < 1.0, "{theme}, {scrolled}, at the end: {before:?} {now:?}");
        }
    }

    fn press(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
    }

    #[test]
    fn no_transition_is_offered_between_the_boxes() {
        let mut test = with(&[5, 6, 7]);
        test.app.cfg.set_mixes("Morning", true);
        settled(&mut test);
        let row = place(&mut test, "Song 6");
        let is_there = |test: &mut TestApp| {
            test.frame(vec![Event::PointerMoved(row)]);
            settled(test);
            test.ctx.read_response(Id::new(("transition", 5_u64, 6_u64, 1_usize))).is_some()
        };
        assert!(is_there(&mut test));
        test.app.selects_all = true;
        settled(&mut test);
        assert!(test.app.is_selecting() && !is_there(&mut test));
    }

    /// The first row that is seen in full, and where.
    fn first_row(test: &mut TestApp, below: f32) -> (String, Pos2) {
        let drawn = settled(test);
        let rows = (1..=300).filter_map(|id| Some((format!("Song {id}"), drawn.texts(&format!("Song {id}")).first()?.center())));
        rows.filter(|(_, place)| place.y > below).min_by(|(_, a), (_, b)| a.y.total_cmp(&b.y)).expect("a row")
    }

    #[test]
    fn removing_songs_above_keeps_the_place_in_the_list() {
        for theme in ["Glass", FLOOD] {
            // the last one: its other copy is far down
            for ids in [(5..=90).collect::<Vec<_>>(), (5..=90).chain([5, 6, 7, 8]).collect()] {
                let mut test = shows(in_theme(theme, WINDOW), entries(&ids));
                for title in ["Song 5", "Song 6", "Song 7", "Song 8"] {
                    click_with(&mut test, Modifiers::COMMAND, title);
                }
                scroll(&mut test, -1500.0);
                let bottom = part_at(&test, Action::Remove, "").bottom();
                let (name, before) = first_row(&mut test, bottom + 20.0);
                choose(&mut test, "Remove");
                assert_eq!(page(&test).len(), ids.len() - 4, "{theme}");
                let now = place(&mut test, &name);
                assert!((now.y - before.y).abs() < 1.0, "{theme}: {name} was at {before:?} and is at {now:?}");
                // and back
                let number = test.app.net.sent();
                test.app.toast_change("Removed".into(), number);
                assert!(test.app.undo_playlist());
                assert_eq!(page(&test), ids, "{theme}");
                let now = place(&mut test, &name);
                assert!((now.y - before.y).abs() < 1.0, "{theme}, undone: {name} was at {before:?} and is at {now:?}");
            }
        }
    }

    #[test]
    fn a_removed_song_does_not_take_the_page_to_its_other_copy() {
        // the other copy has other neighbours
        let ids: Vec<u64> = (5..=90).chain((5..=90).rev()).collect();
        let mut test = with(&ids);
        scroll(&mut test, -1500.0);
        let (first, _) = first_row(&mut test, 80.0);
        let place_of = |name: &str| ids.iter().position(|id| format!("Song {id}") == name).unwrap();
        choose_places(&mut test, place_of(&first) + 1);
        let stays = format!("Song {}", ids[place_of(&first) + 3]);
        let before = place(&mut test, &stays);
        choose(&mut test, "Remove");
        let now = place(&mut test, &stays);
        assert!((now.y - before.y).abs() < 130.0, "{stays} was at {before:?} and is at {now:?}");
    }

    #[test]
    fn removing_all_that_is_above_shows_the_start_of_the_list() {
        let mut test = with(&(5..=90).collect::<Vec<_>>());
        scroll(&mut test, -500.0);
        let last = (5..=90).filter(|id| settled(&mut test).contains(&format!("Song {id}"))).max().unwrap();
        choose_places(&mut test, last as usize - 4);
        let button = place(&mut test, "Remove");
        let mut filter = Vec::new();
        for event in [Event::PointerMoved(button), press(button, true), press(button, false)] {
            test.frame(vec![event]);
        }
        for _ in 0..12 {
            filter.push(test.frame(vec![]).containing("Filter songs").first().map(|rect| rect.top()));
        }
        assert!(filter[0].is_some() && filter.iter().all(|top| *top == filter[11]), "nothing is empty above: {filter:?}");
    }

    /// Selects the first `count` songs of the page.
    fn choose_places(test: &mut TestApp, count: usize) {
        select_all(test);
        let open = test.app.open_playlist.as_ref().unwrap();
        let picked = keyed(open.tracks.iter()).take(count).map(|(_, key, _)| key).collect();
        test.app.selection.as_mut().unwrap().picked = picked;
        settled(test);
    }

    #[test]
    fn the_bar_has_one_line_and_its_buttons_stay() {
        let mut test = shows(flood(WINDOW), entries(&(1..=400).collect::<Vec<_>>()));
        choose(&mut test, "Select");
        let places = |test: &TestApp| [Action::PlayNext, Action::Queue, Action::AddTo, Action::Remove].map(|action| part_at(test, action, ""));
        let before = places(&test);
        let count = part_at(&test, "count", "box");
        assert!(before.iter().all(|place| (place.center().y - count.center().y).abs() < 1.0), "{count:?} {before:?}");
        select_all(&mut test);
        assert!(settled(&mut test).contains("400 selected"));
        assert_eq!(places(&test), before);
        test.app.list_filter = "song 40".into();
        assert!(settled(&mut test).contains("400 selected, 395 not shown"));
        assert_eq!(places(&test), before);
    }

    #[test]
    fn ctrl_and_shift_on_an_artist_pick_the_song() {
        for theme in ["Glass", FLOOD] {
            for modifiers in [Modifiers::COMMAND, Modifiers::SHIFT] {
                let mut test = shows(in_theme(theme, WINDOW), entries(&[5, 6, 7]));
                click_with(&mut test, modifiers, "Artist 6");
                assert!(test.app.view == View::Playlists, "{theme}, {modifiers:?}: the page stays");
                assert_eq!(picked(&test), [6], "{theme}, {modifiers:?}");
                escape(&mut test);
                click(&mut test, "Artist 6");
                assert!(test.app.view == View::Artist, "{theme}: without a key it opens");
            }
        }
    }

    #[test]
    fn select_stays_under_the_pointer() {
        for theme in ["Glass", FLOOD] {
            for scrolled in [0.0, -60.0] {
                let mut test = shows(in_theme(theme, WINDOW), entries(&(5..=80).collect::<Vec<_>>()));
                scroll(&mut test, scrolled);
                let button = place(&mut test, "Select");
                for is_on in [true, false] {
                    test.click(button);
                    let now = place(&mut test, "Select");
                    assert_eq!(test.app.is_selecting(), is_on, "{theme}, {scrolled}");
                    assert!((now.y - button.y).abs() < 1.0, "{theme}, {scrolled}, on: {is_on}: {button:?} {now:?}");
                }
            }
        }
    }

    #[test]
    fn picked_rows_look_different() {
        for theme in ["Glass", FLOOD] {
            let mut test = shows(in_theme(theme, WINDOW), entries(&[5, 6, 7]));
            choose(&mut test, "Select");
            click(&mut test, "Song 6");
            test.frame(vec![Event::PointerMoved(Pos2::ZERO)]);
            let drawn = settled(&mut test);
            let rows = [5, 6, 7].map(|id| drawn.texts(&format!("Song {id}"))[0].center().y);
            let near = |rects: Vec<Rect>, y: f32| rects.iter().any(|rect| (rect.center().y - y).abs() < 14.0);
            assert_eq!(rows.map(|y| near(drawn.texts(icons::CHECK_SQUARE), y)), [false, true, false], "{theme}");
            assert_eq!(rows.map(|y| near(drawn.texts(icons::SQUARE), y)), [true, false, true], "{theme}");
            if theme == "Glass" {
                let grounds = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(rect) if rect.fill == look().card && (rect.rect.height() - 54.0).abs() < 1.0 => Some(rect.rect),
                    _ => None,
                });
                let grounds: Vec<Rect> = grounds.collect();
                assert_eq!(rows.map(|y| near(grounds.clone(), y)), [false, true, false]);
            }
        }
    }

    #[test]
    fn the_bar_is_between_the_filter_and_the_songs() {
        for theme in ["Glass", FLOOD] {
            let mut test = shows(in_theme(theme, WINDOW), entries(&(5..=80).collect::<Vec<_>>()));
            choose(&mut test, "Select");
            let drawn = settled(&mut test);
            let (filter, bar, row) = (drawn.containing("Filter songs")[0], part_at(&test, "count", "box"), drawn.texts("Song 5")[0]);
            assert!(filter.bottom() < bar.top() && bar.bottom() < row.top(), "{theme}: {filter:?} {bar:?} {row:?}");
        }
    }

    #[test]
    fn select_works_while_the_filter_finds_nothing() {
        let mut test = with(&[5, 6]);
        test.app.list_filter = "nothing".into();
        let button = place(&mut test, "Select");
        for is_on in [true, false] {
            test.click(button);
            assert_eq!(test.app.is_selecting(), is_on);
        }
    }

    #[test]
    fn a_queue_made_of_picked_songs_knows_its_list() {
        let mut test = with(&[5, 6]);
        test.app.queue.clear();
        (test.app.current, test.app.playing_from) = (None, None);
        select_all(&mut test);
        choose(&mut test, "Add to queue");
        assert_eq!(test.app.playing_from.as_deref(), Some("Morning"));
    }

    #[test]
    fn ctrl_a_is_not_for_a_list_that_is_covered() {
        let covers: [(&str, Change, Change); 2] = [
            ("the wall", |app| app.open_wall(crate::app::pieces::WallKind::Playlists), App::close_wall),
            ("the drawer", |app| app.open_drawer(crate::app::pieces::Drawer::Queue), |app| app.drawer = None),
        ];
        for (what, open, close) in covers {
            let mut test = shows(flood(WINDOW), entries(&[5, 6]));
            open(&mut test.app);
            settled(&mut test);
            select_all(&mut test);
            assert!(!test.app.selects_all, "{what}: not later either");
            close(&mut test.app);
            settled(&mut test);
            assert!(!test.app.is_selecting(), "{what}");
        }
    }

    #[test]
    fn opening_the_list_again_lets_go_what_it_does_not_have() {
        let mut test = with(&[5, 6, 7]);
        select_all(&mut test);
        test.app.downloads.sign_in(1);
        test.app.downloads.keep(crate::download::store::Collection { kind: "playlist".into(), id: "Morning".into(), title: "Morning".into(), cover: None, tracks: entries(&[5, 6]) });
        test.app.open_playlist_from(&test.app.playlists[0].clone());
        assert_eq!(page(&test), [5, 6]);
        let drawn = settled(&mut test);
        assert!(drawn.contains("2 selected") && !drawn.contains("not shown"));
    }

    #[test]
    fn five_thousand_songs_are_selected_at_once() {
        let ids: Vec<u64> = (1..=5000).collect();
        for has_ids in [true, false] {
            let mut songs = entries(&ids);
            if !has_ids {
                songs.iter_mut().for_each(|song| song.item_id = None);
            }
            let mut test = shows(TestApp::new(WINDOW), songs);
            let of_a_frame = |test: &mut TestApp| {
                settled(test);
                let (before, start) = (allocations(), std::time::Instant::now());
                test.frame(vec![]);
                (allocations() - before, start.elapsed())
            };
            let (without, time) = of_a_frame(&mut test);
            let start = std::time::Instant::now();
            test.app.selects_all = true;
            test.frame(vec![]);
            let all = start.elapsed();
            let (with, time_with) = of_a_frame(&mut test);
            assert_eq!(test.app.selected().len(), 5000);
            println!("ids: {has_ids}: {without} allocations and {time:?}, with a selection {with} and {time_with:?}, selecting all {all:?}");
            assert!(with * 10 <= without * 11, "{without}, with a selection {with}");
            assert!(all.as_secs_f32() < 0.5, "{all:?}");
        }
    }
}
