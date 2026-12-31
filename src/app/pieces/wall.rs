//! The library as a wall of covers. It lies over the page, the large cover and the sung line.

use std::collections::BTreeSet;
use std::time::Duration;

use eframe::egui::emath::easing::cubic_in_out;
use eframe::egui::{
    self, pos2, vec2, Color32, FontId, Id, Rect, Response, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextStyle, TextWrapMode, Ui,
    UiBuilder, Vec2, WidgetInfo, WidgetText, WidgetType,
};

use super::{place_of, points, SCROLL_BAR_REACH};
use crate::app::{
    overlay_play, paint_cover_r, paint_liked_art, playing_bars, playlist_menu, App, CardState, Dialog, HomeLoad, PlAction, Textures,
    LIKED_UUID, SEARCH_HINTS,
};
use crate::model::Playlist;
use crate::net::Cmd;
use crate::theme::layout::{inside, Cell, Drawing, Placed, What};
use crate::theme::parts::{ColorName, ColorRef, Element, Piece, Role};
use crate::theme::read::cell_has;
use crate::theme::{element_look, fill_on, look, popup_look, with_look, Ground};
use crate::ui::{self, icons, pointer_on_hover};

const FADE_SECONDS: f32 = 0.24;
const FLOW_SECONDS: f32 = 1.0;
const BACKGROUND: ColorRef = ColorRef { base: ColorName::Role(Role::Background), opacity: 1.0 };
/// Between two tiles.
const GAP: f32 = 18.0;
/// The least side of a cover, of the window's height.
const LEAST_SIDE: f32 = 0.175;
const NAME: f32 = 14.0;
const NAME_GAP: f32 = 6.0;
const HEAD_GAP: f32 = 14.0;
const BUTTON_GAP: f32 = 8.0;
const LOW_TITLE: f32 = 20.0;
/// So long the pointer stays on a tile before the tile is named below: a large text in a new size costs time
/// and room in the font texture.
const REST_SECONDS: f64 = 0.1;
/// What two edges can differ by and still be the same one.
const HAIR: f32 = 0.5;

/// While they load, without a connection, after a failure, and if there are none.
const MIXES_NOTES: [&str; 4] = ["Loading mixes…", "Mixes need a connection.", "The mixes could not be loaded.", "No mixes yet. TIDAL makes them from what you listen to."];
const ARTISTS_NOTES: [&str; 4] =
    ["Loading artists…", "Artists need a connection.", "The artists could not be loaded.", "You do not follow any artists yet. Open the page of an artist and press Follow."];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub(in crate::app) enum WallKind {
    #[default]
    Playlists,
    Mixes,
    Artists,
}

#[derive(Default)]
pub struct Wall {
    pub is_open: bool,
    pub kind: WallKind,
    /// How far it has come, at an even speed: 0 is closed, 1 is open.
    pub t: f32,
    /// It began to move while the detail view had the copy of the page, so it does not flow.
    pub fades: bool,
    /// Whether the pointer is over the wall and not over the page.
    pub has_pointer: bool,
    /// The id of the playlist under the pointer, and since when it has been the same.
    pub aimed: (Option<String>, f64),
    /// The tile that had the keyboard in the last frame.
    pub focused: Option<Id>,
}

/// The playlist under the pointer, for the elements that name the song otherwise.
#[derive(Clone, PartialEq, Debug)]
pub struct Pointed {
    pub title: String,
    /// How many songs it has, what TIDAL says about a mix, or nothing.
    pub note: String,
}

impl Pointed {
    fn new(playlist: &Playlist) -> Self {
        let note = match playlist.known_track_count() {
            Some(1) => "1 song".to_owned(),
            Some(count) => format!("{count} songs"),
            None if playlist.uuid.starts_with("mix:") => playlist.description.clone().unwrap_or_default(),
            None if playlist.uuid.starts_with("album:") => playlist.creator.as_ref().and_then(|creator| creator.name.clone()).unwrap_or_default(),
            None => String::new(),
        };
        Self { title: playlist.title.clone(), note }
    }
}

/// The part of `view` around the `page` that a wall can cover without touching what is to `keep`.
pub fn wall_area(view: Rect, page: Rect, keep: &[Rect]) -> Rect {
    let mut area = view;
    loop {
        let in_the_way = keep.iter().filter(|kept| kept.is_positive() && kept.intersect(area).size().min_elem() > HAIR);
        let cuts = in_the_way.map(|kept| {
            let cuts = [
                (kept.right() <= page.left() + HAIR).then(|| area.with_min_x(kept.right())),
                (kept.left() >= page.right() - HAIR).then(|| area.with_max_x(kept.left())),
                (kept.bottom() <= page.top() + HAIR).then(|| area.with_min_y(kept.bottom())),
                (kept.top() >= page.bottom() - HAIR).then(|| area.with_max_y(kept.top())),
            ];
            cuts.into_iter().flatten().collect::<Vec<Rect>>()
        });
        // Where there is a choice, what has to go anyway may have made it.
        let cuts = cuts.filter(|cuts| !cuts.is_empty()).min_by_key(Vec::len);
        let Some(largest) = cuts.and_then(|cuts| cuts.into_iter().max_by(|a, b| a.area().total_cmp(&b.area()))) else {
            return area;
        };
        area = largest;
    }
}

/// How many tiles are in a row of this `width`, and the side of their covers.
pub fn tiles(width: f32, window_height: f32) -> (usize, f32) {
    let width = width.max(0.0);
    let count = ((width + GAP) / (LEAST_SIDE * window_height + GAP)).floor().max(1.0);
    (count as usize, (width - GAP * (count - 1.0)) / count)
}

/// What the wall lies over in a view.
pub struct Covered<'a> {
    pub area: Rect,
    /// In line with the contents of the page.
    inside: Rect,
    page: (&'a str, &'a Piece),
    pub names: Vec<&'a str>,
}

/// A cell that the wall may cover, if it can cover all of it.
struct Part<'a> {
    rect: Rect,
    inside: Rect,
    names: Vec<&'a str>,
}

impl<'a> Covered<'a> {
    pub fn find(view: Rect, window: Vec2, drawing: &'a Drawing, placed: &[Placed]) -> Option<Self> {
        let (mut parts, mut keep) = (Vec::new(), Vec::new());
        let (page, page_rect) = sort_cells(drawing, placed, window, &mut parts, &mut keep)?;
        let area = loop {
            let area = wall_area(view, page_rect, &keep);
            let is_cut = |part: &Part| part.rect.intersect(area).is_positive() && !area.expand(HAIR).contains_rect(part.rect);
            let Some(cut) = parts.iter().position(is_cut) else { break area };
            keep.push(parts.swap_remove(cut).rect);
        };
        parts.retain(|part| area.expand(HAIR).contains_rect(part.rect));
        let inside = parts.iter().map(|part| part.inside).filter(Rect::is_positive).reduce(Rect::union).unwrap_or(area);
        Some(Self { area, inside: inside.intersect(area), page, names: parts.into_iter().flat_map(|part| part.names).collect() })
    }
}

/// Answers which cell is the page, and where it is.
fn sort_cells<'a>(
    drawing: &'a Drawing,
    placed: &[Placed],
    window: Vec2,
    parts: &mut Vec<Part<'a>>,
    keep: &mut Vec<Rect>,
) -> Option<((&'a str, &'a Piece), Rect)> {
    let is_page = |piece: &Piece| piece.element == Element::Content;
    let must_stay = |piece: &Piece| !matches!(piece.element, Element::Content | Element::Cover | Element::Lyrics);
    let mut page = None;
    for cell in &drawing.cells {
        let Some(rect) = place_of(placed, cell) else { continue };
        match &cell.what {
            What::Group(inner, _) if cell_has(cell, &is_page) => page = sort_cells(inner, placed, window, parts, keep).or(page),
            _ if cell_has(cell, &must_stay) => keep.push(rect),
            What::Group(_, style) => parts.push(Part { rect, inside: inside(rect, &style.0.padding, window), names: names(cell) }),
            What::Piece(piece) => {
                if is_page(piece) {
                    page = Some(((cell.name.as_str(), piece), rect));
                }
                parts.push(Part { rect, inside: inside(rect, &piece.style.padding, window), names: names(cell) });
            }
        }
    }
    page
}

fn names(cell: &Cell) -> Vec<&str> {
    match &cell.what {
        What::Group(inner, _) => std::iter::once(cell.name.as_str()).chain(inner.cells.iter().flat_map(names)).collect(),
        What::Piece(_) => vec![&cell.name],
    }
}

#[derive(Clone, Copy, PartialEq)]
enum HeadButton {
    Create,
    Import,
    OnlyDownloads,
    Close,
}

impl HeadButton {
    fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::Create => (icons::PLUS, "New playlist"),
            Self::Import => (icons::ARROW_SQUARE_IN, "Import"),
            Self::OnlyDownloads => (icons::DOWNLOAD_SIMPLE, "Downloaded only"),
            Self::Close => (icons::X, "Close"),
        }
    }

    fn tooltip(self, has_label: bool) -> Option<&'static str> {
        match self {
            Self::Import => Some("Make a TIDAL playlist from a Spotify one: paste its link into the search"),
            _ => (!has_label).then_some(self.label().1),
        }
    }
}

impl App {
    pub(in crate::app) fn open_wall(&mut self, kind: WallKind) {
        self.show_view();
        // It would go to its results.
        self.search_pending = None;
        if self.wall.kind != kind {
            self.wall.kind = kind;
            (self.pointed, self.wall.aimed, self.wall.focused) = Default::default();
        }
        self.wall.is_open = true;
        self.move_wall();
    }

    pub(super) fn shows_wall(&self, kind: WallKind) -> bool {
        self.wall.is_open && self.wall.kind == kind
    }

    pub(in crate::app) fn has_wall(&self) -> bool {
        self.wall.is_open
    }

    pub fn close_wall(&mut self) {
        self.wall.is_open = false;
        self.move_wall();
    }

    fn move_wall(&self) {
        if let Some(ctx) = self.egui_ctx.as_ref().filter(|_| self.wall.t != self.wall.goal()) {
            ui::repaint_in(ctx, Duration::ZERO);
        }
    }

    /// Whether a wall in motion flows in and does not fade, in a view that has a flood or not.
    pub(super) fn wall_flows(&mut self, has_flood: bool) -> bool {
        if !self.draws_detail() {
            self.wall.fades = self.wall.t != self.wall.goal() && (self.wall.fades || self.stage.opening.has_the_copy());
        }
        has_flood && self.flooded.painter.can_keep() && !self.wall.fades
    }

    /// Answers whether anything of it can be seen. It `flows` in or fades.
    pub(super) fn step_wall(&mut self, ctx: &egui::Context, flows: bool) -> bool {
        let goal = self.wall.goal();
        if self.draws_detail() {
            // The copy shows how far it has come, and it goes on from there if the detail view turns back.
            if !self.stage.opening.moves() {
                self.wall.t = goal;
            }
            return false;
        }
        if self.wall.t != goal {
            let step = ui::glide_time(ctx) / if flows { FLOW_SECONDS } else { FADE_SECONDS };
            self.wall.t = if self.wall.is_open { (self.wall.t + step).min(1.0) } else { (self.wall.t - step).max(0.0) };
        }
        #[cfg(debug_assertions)]
        if let Some(t) = self.shot.wall.filter(|_| self.wall.is_open) {
            self.wall.t = self.wall.t.min(t);
        }
        self.move_wall();
        self.wall.t > 0.0
    }

    /// While something moves over `area`, the keyboard could set off something there that nobody sees.
    pub(super) fn take_keyboard_from(&self, ui: &Ui, area: Rect, but_for_text: bool) {
        let Some(id) = ui.memory(egui::Memory::focused) else { return };
        if but_for_text && egui::TextEdit::load_state(ui.ctx(), id).is_some() {
            return;
        }
        let Some(response) = ui.ctx().read_response(id) else { return };
        let is_seen = response.interact_rect.is_positive() && !area.contains(response.interact_rect.center());
        if response.layer_id == ui.layer_id() && !is_seen {
            response.surrender_focus();
        }
    }

    pub(super) fn forget_pointed_without_wall(&mut self) {
        if !self.wall.is_open || self.draws_detail() {
            (self.pointed, self.wall.aimed) = Default::default();
        }
    }

    /// Lays the view out anew for the playlist under the pointer, unless its name would move the wall away from
    /// the pointer. `placed` is the view with the song.
    pub(super) fn arrange_pointed<'d>(&mut self, ui: &Ui, drawing: &'d Drawing, placed: Vec<Placed<'d>>) -> Vec<Placed<'d>> {
        if self.pointed.is_none() {
            return placed;
        }
        let (area, window) = (ui.max_rect(), ui.ctx().screen_rect().size());
        let wall = |placed: &[Placed]| Covered::find(area, window, drawing, placed).map(|wall| (wall.area, wall.inside));
        let of_song = (std::mem::take(&mut self.rects.missing), std::mem::take(&mut self.rects.extras), self.rects.area_opens_detail);
        let named = self.arrange_with_menu(ui, drawing);
        if wall(&named) == wall(&placed) {
            return named;
        }
        (self.rects.missing, self.rects.extras, self.rects.area_opens_detail) = of_song;
        placed
    }

    fn aim_at(&mut self, ctx: &egui::Context, playlist: Option<&Playlist>) {
        let now = ctx.input(|input| input.time);
        let id = playlist.map(|playlist| playlist.uuid.as_str());
        if self.wall.aimed.0.as_deref() != id {
            self.wall.aimed = (id.map(str::to_owned), now);
        }
        let pointed = playlist.map(Pointed::new);
        if self.pointed == pointed {
            return;
        }
        let left = REST_SECONDS - (now - self.wall.aimed.1);
        if left < 0.001 {
            self.pointed = pointed;
        }
        ui::repaint_in(ctx, Duration::from_secs_f64(if left < 0.001 { 0.0 } else { left }));
    }

    /// `ground` is what lies below the whole view, and `taken` what the app draws over the wall.
    pub(super) fn draw_wall(&mut self, ui: &Ui, covered: &Covered, ground: Ground, taken: &[Rect], flows: bool) {
        let (fill, ground) = fill_on(BACKGROUND, ground);
        self.rects.own_grounds.extend(ground.breaks_glass.then_some(covered.area));
        #[cfg(test)]
        self.rects.places.push(("wall".into(), covered.area));
        let builder = UiBuilder::new().layer_id(ui.layer_id()).max_rect(covered.inside).style(ui.style().clone());
        let mut wall = Ui::new(ui.ctx().clone(), Id::new("wall"), builder);
        wall.set_clip_rect(covered.area.intersect(ui.clip_rect()));
        if !flows {
            wall.set_opacity(cubic_in_out(self.wall.t));
        }
        wall.painter().rect_filled(covered.area, 0.0, fill);
        if self.wall.has_pointer {
            wall.interact(covered.area, wall.id().with("ground"), Sense::click_and_drag());
        }
        let page = self.sized(covered.page.0, covered.page.1);
        self.name_size = page.style.size.map(|_| points(&page));
        with_look(element_look(page.style.color, ground), || {
            ui::use_look(&mut wall);
            let below = self.wall_head(&mut wall, covered.inside, taken) + HEAD_GAP;
            let reach = (covered.area.right() - covered.inside.right()).clamp(0.0, SCROLL_BAR_REACH);
            let room = Rect::from_min_max(pos2(covered.inside.left(), below), covered.inside.max);
            if room.is_positive() {
                self.wall_tiles(&mut wall, room, reach);
            } else {
                self.aim_at(wall.ctx(), None);
            }
        });
    }

    /// Answers where it ends.
    fn wall_head(&mut self, ui: &mut Ui, room: Rect, taken: &[Rect]) -> f32 {
        let title = |app: &Self, size: Option<f32>| {
            let text = app.heading(match app.wall.kind {
                WallKind::Playlists => "Playlists",
                WallKind::Mixes => "Mixes",
                WallKind::Artists => "Artists",
            });
            WidgetText::from(size.map_or(text.clone(), |size| text.size(size))).into_galley(ui, Some(TextWrapMode::Extend), f32::INFINITY, TextStyle::Heading)
        };
        let (large, low) = (title(self, None), title(self, Some(LOW_TITLE)));
        let mut others = Vec::new();
        if self.wall.kind == WallKind::Playlists {
            others.extend([HeadButton::Create, HeadButton::Import]);
            others.extend(self.downloads.signed_in().then_some(HeadButton::OnlyDownloads));
        }

        let mut row = room.with_max_y(room.top() + large.size().y.max(ui::PLAIN_BUTTON));
        let strip = row;
        for tile in taken.iter().filter(|tile| tile.intersects(strip)) {
            if tile.center().x > strip.center().x {
                row.max.x = tile.left() - BUTTON_GAP;
            } else {
                row.min.x = tile.right() + BUTTON_GAP;
            }
        }
        let plain = Vec2::splat(ui::PLAIN_BUTTON);
        let labelled = |button: HeadButton| ui::action_button_size(ui, button.label().0, button.label().1) + vec2(HAIR, 0.0);
        let width = |title: f32, size: &dyn Fn(HeadButton) -> Vec2| {
            title + 2.0 * BUTTON_GAP + others.iter().chain([&HeadButton::Close]).map(|button| size(*button).x + BUTTON_GAP).sum::<f32>()
        };
        let has_labels = width(large.size().x, &labelled) <= row.width();
        let shown = [&large, &low].into_iter().find(|title| has_labels || width(title.size().x, &|_| plain) <= row.width());
        if shown.is_none_or(|title| title.size().y < large.size().y) {
            row.max.y = row.top() + ui::PLAIN_BUTTON;
        }

        let size = |button: HeadButton| if has_labels { labelled(button) } else { plain };
        let centered = |left: f32, middle: f32, size: Vec2| Rect::from_min_size(pos2(left, middle - size.y / 2.0), size);
        let middle = row.center().y;
        let close = centered(row.right() - size(HeadButton::Close).x, middle, size(HeadButton::Close));
        let mut places = vec![(HeadButton::Close, close)];
        let mut left = row.left();
        if let Some(title) = shown {
            ui.painter().galley(pos2(left, middle - title.size().y / 2.0), title.clone(), look().text);
            left += title.size().x + 2.0 * BUTTON_GAP;
        }
        let mut middle = middle;
        for button in others {
            let is_beside_something = left > row.left() || middle == close.center().y;
            if left + size(button).x > close.left() - BUTTON_GAP && is_beside_something {
                left = row.left();
                middle += ui::PLAIN_BUTTON;
            }
            places.push((button, centered(left, middle, size(button))));
            left += size(button).x + BUTTON_GAP;
        }

        for (button, place) in &places {
            let (icon, label) = button.label();
            let is_on = *button == HeadButton::OnlyDownloads && self.library_downloads;
            let mut child = ui.new_child(UiBuilder::new().id_salt(label).max_rect(*place));
            let sense = if self.wall.has_pointer { Sense::click() } else { Sense::hover() };
            let mut response = if has_labels {
                ui::action_button_with(&mut child, sense, icon, label, is_on)
            } else {
                let response = child.allocate_exact_size(plain, sense).1;
                ui::paint_plain_button(&child, &response, icon, is_on);
                response
            };
            if let Some(tooltip) = button.tooltip(has_labels).filter(|_| self.wall.has_pointer) {
                response = response.on_hover_text(tooltip);
            }
            if response.clicked() {
                match button {
                    HeadButton::Create => self.dialog = Some(Dialog::Create { text: String::new() }),
                    HeadButton::Import => self.ask_for_link(ui.ctx()),
                    HeadButton::OnlyDownloads => self.library_downloads = !self.library_downloads,
                    HeadButton::Close => self.close_wall(),
                }
            }
        }
        middle + row.height() / 2.0
    }

    /// An import starts with a link in the search field.
    fn ask_for_link(&mut self, ctx: &egui::Context) {
        self.search_query.clear();
        self.search_pending = None;
        self.perform_search(false);
        self.search_hint = SEARCH_HINTS.iter().position(|hint| hint.starts_with("Paste")).unwrap_or(self.search_hint);
        self.go_search();
        self.focus_search(ctx);
    }

    /// `reach` is how far the scroll bar can lie out to the right.
    fn wall_tiles(&mut self, ui: &mut Ui, room: Rect, reach: f32) {
        let kind = self.wall.kind;
        let only_downloads = kind == WallKind::Playlists && self.library_downloads && self.downloads.signed_in();
        let all = match kind {
            WallKind::Mixes => self.mixes().into_iter().cloned().collect(),
            WallKind::Playlists if only_downloads => self.downloaded_playlists(0..usize::MAX),
            WallKind::Playlists => self.known_playlists(0..usize::MAX),
            WallKind::Artists => self.followed().cloned().collect(),
        };
        let (per_row, side) = tiles(room.width(), ui.ctx().screen_rect().height());
        let fonts = [FontId::proportional(NAME), FontId::new(NAME, ui::strong_family())];
        let name_height = ui.fonts(|all| fonts.map(|font| all.row_height(&font))).into_iter().fold(0.0, f32::max);
        let pitch = side + NAME_GAP + name_height + GAP;
        let rows = all.len().div_ceil(per_row);
        let open = self.list_of_page();
        let takes_clicks = self.wall.has_pointer;
        let (mut chosen, mut want, mut asks_again) = (None, Vec::new(), false);
        let (mut hovered, mut with_menu, mut now_focused) = (None, None, None);

        let mut ui = ui.new_child(UiBuilder::new().max_rect(room.with_max_x(room.right() + reach)));
        // Each of the walls has its own way back to where one was, and so has the filter.
        let scroll_id = Id::new(("tiles", kind, only_downloads));
        let mut area = ScrollArea::vertical().id_salt(scroll_id).auto_shrink([false, false]).animated(false);
        if let Some(offset) = self.shrink.end_of(scroll_id, room.height()) {
            area = area.vertical_scroll_offset(offset);
        }
        let shown = area.enable_scrolling(takes_clicks).drag_to_scroll(takes_clicks).show_viewport(&mut ui, |ui, seen| {
            let (grid, _) = ui.allocate_exact_size(vec2(room.width(), (rows as f32 * pitch - GAP).max(0.0)), Sense::hover());
            // The scroll area shows a hair more than its own room.
            let row_at = |y: f32| (y / pitch).floor().max(0.0) as usize;
            let visible = row_at(seen.top() - 4.0)..row_at(seen.bottom() + 4.0) + 1;
            let near = visible.start.saturating_sub(1)..visible.end + 1;
            let grid_id = ui.id();
            let id = |index: usize| grid_id.with((index, &all[index].uuid));
            // Tab goes to what comes next in the frame, so the tiles around the one with the keyboard are there too.
            let focused = ui.memory(|memory| memory.focused()).and_then(|focused| (0..all.len()).find(|index| id(*index) == focused));
            let around = focused.map(|index| index / per_row).map_or(0..0, |row| row.saturating_sub(1)..row + 2);
            let reachable: BTreeSet<usize> = near.clone().chain(around).filter(|row| *row < rows).collect();
            for row in reachable {
                for (column, playlist) in all[row * per_row..].iter().take(per_row).enumerate() {
                    if near.contains(&row) {
                        want.extend(playlist.cover_url());
                    }
                    let corner = grid.min + vec2(column as f32 * (side + GAP), row as f32 * pitch);
                    let cover = Rect::from_min_size(corner, Vec2::splat(side));
                    let tile = Tile {
                        id: id(row * per_row + column),
                        cover,
                        rect: cover.with_max_y(cover.bottom() + NAME_GAP + name_height),
                        is_open: open.as_deref() == Some(playlist.uuid.as_str()),
                        takes_clicks,
                    };
                    let response = tile.interact(ui, playlist);
                    if response.has_focus() {
                        now_focused = Some(tile.id);
                        // Enter on a tile that was scrolled away only brings it back.
                        if self.wall.focused != now_focused || (response.clicked() && !visible.contains(&row)) {
                            ui.scroll_to_rect(tile.rect, None);
                        }
                    }
                    if !visible.contains(&row) {
                        continue;
                    }
                    let (action, has_menu) = tile.draw(ui, response, &self.textures, playlist, &self.card_state(playlist));
                    if let Some(action) = action {
                        chosen = Some((playlist.clone(), action));
                    }
                    if takes_clicks && ui.rect_contains_pointer(tile.rect) {
                        hovered = Some(playlist);
                    }
                    if has_menu {
                        with_menu = Some(playlist);
                    }
                }
            }
            match kind {
                WallKind::Playlists => self.wall_note(ui, only_downloads, all.is_empty()),
                WallKind::Mixes if all.is_empty() => asks_again = self.load_note(ui, self.home_load, MIXES_NOTES),
                WallKind::Mixes => {}
                WallKind::Artists if all.is_empty() => asks_again = self.load_note(ui, self.artists_state(), ARTISTS_NOTES),
                WallKind::Artists => {}
            }
        });
        if self.wall.is_open {
            self.shrink.report(ui.ctx(), scroll_id, &shown);
        }
        self.wall.focused = now_focused;
        self.request_all(want);
        self.aim_at(ui.ctx(), with_menu.or(hovered));
        if let Some((playlist, action)) = chosen {
            self.apply_pl_action(playlist, action);
        }
        if asks_again && kind == WallKind::Artists {
            self.ask_again_for_saved();
        } else if asks_again && self.net.send(Cmd::LoadHome) {
            self.home_load = HomeLoad::Waiting;
        }
    }

    /// Why there is little to see.
    fn wall_note(&self, ui: &mut Ui, only_downloads: bool, is_empty: bool) {
        let shows_downloads = only_downloads || self.knows_only_downloads();
        let note = if shows_downloads {
            is_empty.then_some("Nothing is downloaded yet.")
        } else if !self.playlists.is_empty() {
            None
        } else if self.playlists_loading {
            Some("Loading playlists…")
        } else if self.saved_lists().next().is_some() {
            None
        } else {
            Some("You have no playlists yet.")
        };
        let Some(note) = note else { return };
        ui.add_space(if is_empty { 0.0 } else { GAP });
        ui.horizontal_wrapped(|ui| {
            if !shows_downloads && self.playlists_loading {
                ui::spinner(ui);
            }
            ui.label(RichText::new(note).color(look().text_dim));
        });
    }

    /// Why nothing is there. Answers whether to ask for it again.
    fn load_note(&self, ui: &mut Ui, load: HomeLoad, [waits, needs_connection, failed, is_empty]: [&str; 4]) -> bool {
        let note = match load {
            HomeLoad::Waiting => waits,
            HomeLoad::Failed if self.offline => needs_connection,
            HomeLoad::Failed => failed,
            HomeLoad::Done => is_empty,
        };
        ui.horizontal_wrapped(|ui| {
            if load == HomeLoad::Waiting {
                ui::spinner(ui);
            }
            ui.label(RichText::new(note).color(look().text_dim));
        });
        if load != HomeLoad::Failed || self.offline {
            return false;
        }
        ui.add_space(BUTTON_GAP);
        let sense = if self.wall.has_pointer { Sense::click() } else { Sense::hover() };
        ui::action_button_with(ui, sense, icons::ARROW_CLOCKWISE, "Try again", false).clicked()
    }
}

impl Wall {
    fn goal(&self) -> f32 {
        if self.is_open { 1.0 } else { 0.0 }
    }

    pub(super) fn is_at_rest(&self) -> bool {
        self.t == self.goal()
    }
}

struct Tile {
    id: Id,
    cover: Rect,
    /// With the name.
    rect: Rect,
    /// The page shows this playlist.
    is_open: bool,
    takes_clicks: bool,
}

impl Tile {
    fn interact(&self, ui: &Ui, playlist: &Playlist) -> Response {
        let response = ui.interact(self.rect, self.id, if self.takes_clicks { Sense::click() } else { Sense::hover() });
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &playlist.title));
        response
    }

    /// Answers what was chosen, and whether its menu is open.
    fn draw(&self, ui: &mut Ui, response: Response, textures: &Textures, playlist: &Playlist, state: &CardState) -> (Option<PlAction>, bool) {
        let l = look();
        let mut action = None;
        // artists are round, also where the theme has square corners
        let is_round = playlist.uuid.starts_with("artist:");
        let corners = if is_round { egui::CornerRadius::from(self.cover.width() / 2.0) } else { l.round(12.0) };
        if playlist.uuid == LIKED_UUID {
            paint_liked_art(ui, self.cover, corners, 0);
        } else {
            paint_cover_r(ui, textures, playlist.cover_url().as_deref(), self.cover, corners);
        }
        if response.has_focus() {
            ui.painter().rect_stroke(self.cover, corners, Stroke::new(2.0_f32, l.accent), StrokeKind::Outside);
        }

        let radius = (self.cover.width() * 0.3).min(20.0);
        let button = self.cover.right_bottom() - Vec2::splat(radius * 1.3);
        if self.takes_clicks && ui.rect_contains_pointer(self.rect) {
            pointer_on_hover(&response);
            let pause = state.playing_here && state.playing;
            let play = overlay_play(ui, button, radius, pause, self.id.with("play"));
            let label = if pause { "Pause" } else { "Play" };
            play.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{label} {}", playlist.title)));
            if play.clicked() {
                action = Some(PlAction::Play);
            }
        } else if state.playing_here {
            let radius = radius * 0.85;
            ui::disc(ui.painter(), button, radius, l.accent);
            playing_bars(ui, button, radius, l.on_accent, &state.bars, state.playing);
        }

        let font = if self.is_open { FontId::new(NAME, ui::strong_family()) } else { FontId::proportional(NAME) };
        let mut job = egui::text::LayoutJob::simple_singleline(playlist.title.clone(), font, Color32::PLACEHOLDER);
        job.wrap = egui::text::TextWrapping::truncate_at_width(self.cover.width());
        let name = ui.painter().layout_job(job);
        let is_cut_off = name.elided;
        let indent = if is_round { (self.cover.width() - name.size().x) / 2.0 } else { 0.0 };
        ui.painter().galley(self.cover.left_bottom() + vec2(indent, NAME_GAP), name, if state.playing_here { l.accent } else { l.text });

        let response = if is_cut_off && self.takes_clicks { response.on_hover_text(&playlist.title) } else { response };
        // A context menu makes what it belongs to sense clicks. An open one stays when the pointer leaves the wall.
        let has_menu = response.context_menu_opened();
        if self.takes_clicks || has_menu {
            response.context_menu(|ui| with_look(popup_look(), || playlist_menu(ui, state, &mut action)));
        }
        (action.or_else(|| response.clicked().then_some(PlAction::Open)), has_menu)
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::epaint::ClippedShape;
    use eframe::egui::output::OutputEvent;
    use eframe::egui::{pos2, vec2, Color32, ColorImage, Event, Id, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, Shape, StrokeKind, TextureOptions, Vec2};

    use super::super::tests::{flood, only, place, themed, WINDOW};
    use super::super::text_nav::tests as in_nav;
    use super::super::Drawer;
    use super::{tiles, wall_area, Wall, WallKind};
    use crate::config::Motion;
    use crate::flood::{Hole, Shore, Side, EDGE_POINTS};
    use crate::flood_gl::State;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::{Dialog, HomeLoad, Loc, PlAction, TrackAction, View as Page, LIKED_UUID, SEARCH_HINTS};
    use crate::demo::home_sections;
    use crate::download::store::Collection;
    use crate::model::{Artist, Playlist, Saved, SavedKind};
    use crate::net::{Cmd, Ev};
    use crate::theme::read::read;
    use crate::ui::icons;

    const BOARD: &str = include_str!("../../../examples/themes/board.toml");

    fn board(window: Vec2) -> TestApp {
        let mut test = TestApp::new(window);
        test.pick(read(BOARD).unwrap_or_else(|problem| panic!("{problem}")));
        test.wait_for_fonts();
        test
    }

    /// Flood on a graphics card that cannot copy the page.
    fn fading() -> TestApp {
        let test = flood(WINDOW);
        test.app.flooded.painter.fail_to_keep();
        test
    }

    fn settled(test: &mut TestApp) -> Drawn {
        for _ in 0..14 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    fn opened(mut test: TestApp) -> TestApp {
        test.app.open_wall(WallKind::Playlists);
        settled(&mut test);
        assert_eq!(test.app.wall.t, 1.0);
        test
    }

    fn lists(count: usize) -> Vec<Playlist> {
        let list = |n| Playlist { uuid: format!("p{n}"), title: format!("List {n}"), square_image: Some(format!("https://covers.test/{n}")), ..Default::default() };
        (1..=count).map(list).collect()
    }

    fn escape() -> Event {
        Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }
    }

    fn turn_wheel(test: &mut TestApp, at: Pos2, points: f32) {
        test.frame(vec![Event::PointerMoved(at)]);
        test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -points), modifiers: Modifiers::NONE }]);
        for _ in 0..30 {
            test.frame(vec![]);
        }
    }

    /// `text` where it lies on the wall.
    #[track_caller]
    fn on_wall(test: &TestApp, drawn: &Drawn, text: &str) -> Rect {
        let wall = place(test, "wall");
        let all = drawn.texts(text);
        let found: Vec<Rect> = all.iter().copied().filter(|text| wall.contains(text.center())).collect();
        assert_eq!(found.len(), 1, "\"{text}\" on {wall:?}: {all:?}");
        found[0]
    }

    /// The cover above this name.
    #[track_caller]
    fn cover_of(test: &mut TestApp, name: &str) -> Rect {
        let drawn = settled(test);
        let name = on_wall(test, &drawn, name);
        let covers = squares(&drawn);
        let above = covers.iter().filter(|cover| (cover.left() - name.left()).abs() < 2.0 && cover.bottom() < name.center().y);
        *above.max_by(|a, b| a.bottom().total_cmp(&b.bottom())).unwrap_or_else(|| panic!("no cover above {name:?}: {covers:?}"))
    }

    /// Everything as large as a cover, whether it is a picture, the room for one or the liked songs.
    fn squares(drawn: &Drawn) -> Vec<Rect> {
        let square = |clipped: &ClippedShape| match &clipped.shape {
            Shape::Rect(shape) => Some(shape.rect),
            Shape::Mesh(mesh) => Some(mesh.calc_bounds()),
            _ => None,
        };
        drawn.shapes.iter().filter_map(square).filter(|rect| rect.width() > 45.0 && (rect.width() - rect.height()).abs() < 0.1).collect()
    }

    fn play_button(cover: Rect) -> Pos2 {
        let from_corner = (cover.width() * 0.3).min(20.0) * 1.3;
        cover.right_bottom() - Vec2::splat(from_corner)
    }

    fn asked(test: &mut TestApp) -> Vec<Cmd> {
        std::iter::from_fn(|| test.commands.try_recv().ok()).collect()
    }

    fn scroll_of(test: &mut TestApp, name: &str) -> f32 {
        cover_of(test, name).top()
    }

    #[test]
    fn the_wall_covers_page_cover_and_lyrics_but_not_nav_or_controls() {
        let check = |test: TestApp, kept: &[&str], covered: &[&str], wanted: &dyn Fn(&TestApp) -> Rect| {
            let test = opened(test);
            let wall = place(&test, "wall");
            let wanted = wanted(&test);
            assert!((wall.min - wanted.min).length() < 0.1 && (wall.max - wanted.max).length() < 0.1, "{wall:?} instead of {wanted:?}");
            for name in kept {
                let shared = place(&test, name).intersect(wall);
                assert!(!shared.is_positive() || shared.area() < 1.0, "{name} is covered: {shared:?}");
            }
            for name in covered {
                assert!(wall.expand(0.5).contains_rect(place(&test, name)), "{name} can be seen beside {wall:?}");
            }
        };
        let right_of_nav = |test: &TestApp| Rect::from_min_max(pos2(place(test, "nav").right(), 0.0), pos2(WINDOW.x, place(test, "foot").top()));
        check(flood(WINDOW), &["nav", "foot", "controls", "title"], &["content", "cover", "lyrics"], &right_of_nav);
        let below_tools = |test: &TestApp| Rect::from_min_max(pos2(0.0, place(test, "tools").bottom()), pos2(place(test, "nav").left(), WINDOW.y));
        check(board(WINDOW), &["nav", "player", "tools", "cover", "lyrics"], &["content"], &below_tools);
        let mirrored = "columns = [\"1fr\", \"190\"]\nrows = [\"1fr\", \"88\"]\nlayout = \"content nav\\ncontrols controls\"\n[main.nav]\nstyle = \"text\"";
        let left_of_nav = |test: &TestApp| Rect::from_min_max(Pos2::ZERO, pos2(place(test, "nav").left(), place(test, "controls").top()));
        check(themed(mirrored), &["nav", "controls"], &["content"], &left_of_nav);
        let without_nav = "rows = [\"1fr\", \"88\", \"44\"]\nlayout = \"content\\ncontrols\\nsettings\"";
        check(themed(without_nav), &["controls"], &["content"], &|test| Rect::from_min_max(Pos2::ZERO, pos2(WINDOW.x, place(test, "controls").top())));
        // Of the title below the cover all can be seen, so the cover beside the page is too.
        let split = "columns = [\"1fr\", \"300\"]\nrows = [\"300\", \"1fr\", \"88\", \"44\"]\nlayout = \"content cover\\ncontent title\\ncontrols controls\\nsettings settings\"";
        check(themed(split), &["cover", "title", "controls"], &["content"], &|test| {
            Rect::from_min_max(Pos2::ZERO, pos2(place(test, "cover").left(), place(test, "controls").top()))
        });
    }

    #[test]
    fn the_wall_takes_the_most_room_that_is_left() {
        let rect = |x: std::ops::Range<f32>, y: std::ops::Range<f32>| Rect::from_min_max(pos2(x.start, y.start), pos2(x.end, y.end));
        let (view, page) = (rect(0.0..1000.0, 0.0..800.0), rect(200.0..700.0, 100.0..600.0));
        assert_eq!(wall_area(view, page, &[]), view);
        assert_eq!(wall_area(view, page, &[rect(0.0..150.0, 0.0..800.0)]), rect(150.0..1000.0, 0.0..800.0));
        // In a corner it can go beside it or below it.
        assert_eq!(wall_area(view, page, &[rect(750.0..1000.0, 0.0..50.0)]), rect(0.0..1000.0, 50.0..800.0));
        assert_eq!(wall_area(view, page, &[rect(950.0..1000.0, 0.0..90.0)]), rect(0.0..950.0, 0.0..800.0));
        // What has to go anyway comes first.
        assert_eq!(wall_area(view, page, &[rect(950.0..1000.0, 0.0..90.0), rect(0.0..1000.0, 0.0..100.0)]), rect(0.0..1000.0, 100.0..800.0));
        // Without a size it is in nobody's way, and nothing takes room from the page.
        assert_eq!(wall_area(view, page, &[rect(300.0..300.0, 0.0..800.0), rect(300.0..400.0, 200.0..300.0)]), view);
        for bad in [f32::NAN, f32::INFINITY] {
            assert!(wall_area(view, page, &[rect(bad..bad, 0.0..800.0)]).contains_rect(page));
        }
    }

    #[test]
    fn as_many_tiles_as_fit() {
        for (width, height, wanted) in [
            (240.0, 300.0, 3), (240.0, 600.0, 2), (240.0, 900.0, 1),
            (700.0, 300.0, 10), (700.0, 600.0, 5), (700.0, 900.0, 4),
            (1186.0, 300.0, 17), (1186.0, 600.0, 9), (1186.0, 900.0, 6),
            (1700.0, 300.0, 24), (1700.0, 600.0, 13), (1700.0, 900.0, 9),
        ] {
            let (count, side) = tiles(width, height);
            assert_eq!(count, wanted, "in {width} x {height}");
            assert!(side >= 0.175 * height, "{side} in {width} x {height}");
            let row = count as f32 * side + (count - 1) as f32 * 18.0;
            assert!((row - width).abs() < 0.01, "a row of {row} in {width}");
        }
        for (width, height) in [(30.0, 900.0), (0.0, 0.0), (-5.0, 600.0)] {
            let (count, side) = tiles(width, height);
            assert!(count == 1 && side >= 0.0 && side <= width.max(0.0), "{count} of {side} in {width}");
        }
    }

    #[test]
    fn a_tile_opens_and_its_button_plays() {
        let mut test = opened(flood(WINDOW));
        asked(&mut test);
        let play = play_button(cover_of(&mut test, "Evening"));
        test.click(play);
        assert!(asked(&mut test).iter().any(|cmd| matches!(cmd, Cmd::LoadPlaylist { uuid } if uuid == "Evening")));
        assert!(matches!(&test.app.pending[..], [(playlist, PlAction::Play)] if playlist.uuid == "Evening"));
        assert!(test.app.wall.is_open && test.app.open_playlist.is_none());

        // While a song loads, the app itself remembers whether it is to play.
        test.app.playing_from = Some("Evening".into());
        (test.app.loading, test.app.autoplay) = (Some(2), true);
        let pause = test.frame(vec![Event::PointerMoved(play)]);
        assert!(pause.texts(icons::PAUSE).iter().any(|icon| icon.contains(play)), "it says that a click pauses");
        test.click(play);
        assert!(!test.app.playing && test.app.wall.is_open);
        test.click(play);
        assert!(test.app.playing);

        let cover = cover_of(&mut test, "Evening");
        test.click(cover.left_top() + Vec2::splat(20.0));
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some("Evening"));
        assert!(!test.app.wall.is_open);
        settled(&mut test);
        assert_eq!(test.app.wall.t, 0.0);

        let mut test = opened(test);
        let drawn = settled(&mut test);
        let name = on_wall(&test, &drawn, "Morning").center();
        test.click(name);
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some("Morning"));
    }

    #[test]
    fn a_right_click_opens_the_menu_of_the_playlist() {
        let mut test = opened(flood(WINDOW));
        let at = cover_of(&mut test, "Evening").center();
        let drawn = test.press(at, PointerButton::Secondary);
        assert!(["Play", "Open", "Edit details", "Delete"].iter().all(|label| drawn.contains(label)));
        assert!(test.app.wall.is_open && test.app.open_playlist.is_none());
    }

    #[test]
    fn everything_in_the_head_works() {
        let open = || opened(flood(WINDOW));
        let press = |test: &mut TestApp, label: &str| {
            let drawn = settled(test);
            let at = on_wall(test, &drawn, label).center();
            test.click(at);
            settled(test)
        };
        let mut test = open();
        assert!(on_wall(&test, &settled(&mut open()), "Playlists").top() < place(&test, "content").top() + 20.0);
        press(&mut test, "New playlist");
        assert!(matches!(test.app.dialog, Some(Dialog::Create { .. })) && test.app.wall.is_open);

        let mut test = open();
        test.app.search_query = "neon".into();
        press(&mut test, "Import");
        assert!(!test.app.wall.is_open && test.app.view == Page::Search && test.app.search_query.is_empty());
        assert!(SEARCH_HINTS[test.app.search_hint].starts_with("Paste a Spotify"));
        asked(&mut test);
        test.frame(vec![Event::Paste("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".into())]);
        test.frame(vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        assert!(asked(&mut test).iter().any(|cmd| matches!(cmd, Cmd::ImportSpotify { .. })), "the pasted link is read");

        let mut test = open();
        assert!(!settled(&mut test).contains("Downloaded only"), "downloads are not signed in");
        test.app.downloads.sign_in(1);
        test.app.downloads.keep(Collection { kind: "playlist".into(), id: "kept".into(), title: "Kept".into(), cover: None, tracks: vec![song(5)] });
        let drawn = press(&mut test, "Downloaded only");
        assert!(drawn.contains("Kept") && test.app.library_downloads);
        let wall = place(&test, "wall");
        assert!(drawn.texts("Evening").iter().all(|text| !wall.contains(text.center())));
        let drawn = press(&mut test, "Downloaded only");
        on_wall(&test, &drawn, "Evening");
        assert!(!drawn.contains("Kept"));

        press(&mut test, "Close");
        assert!(!test.app.wall.is_open && test.app.wall.t == 0.0);
        assert!(test.app.view == Page::Playlists && test.app.open_playlist.is_none());
    }

    #[test]
    fn import_says_what_it_does_and_the_field_what_comes_next() {
        for window in [WINDOW, vec2(960.0, 600.0), vec2(480.0, 300.0)] {
            let mut test = opened(flood(window));
            test.app.search_query = "neon".into();
            test.app.results = Some(crate::model::SearchResults::default());
            let drawn = settled(&mut test);
            let button = on_wall(&test, &drawn, icons::ARROW_SQUARE_IN).center();
            test.frame(vec![Event::PointerMoved(button)]);
            let tooltip = "Make a TIDAL playlist from a Spotify one: paste its link into the search";
            assert!(settled(&mut test).contains(tooltip), "in {window:?}");

            test.app.search_pending = Some(std::time::Instant::now());
            test.click(button);
            let drawn = settled(&mut test);
            assert!(test.app.view == Page::Search && test.app.results.is_none() && test.app.search_pending.is_none());
            let hint = only(&drawn, SEARCH_HINTS[test.app.search_hint]);
            let page = place(&test, "content");
            assert!(hint.left() > page.left() + 40.0 && hint.right() < page.right(), "{hint:?} in {page:?}");
        }
    }

    #[test]
    fn a_second_click_on_playlists_closes_the_wall() {
        let mut test = flood(WINDOW);
        let nav = place(&test, "nav");
        let word = |test: &mut TestApp| settled(test).texts("Playlists").into_iter().find(|word| nav.contains(word.center())).unwrap().center();
        let at = word(&mut test);
        test.click(at);
        assert!(test.app.wall.is_open && test.app.drawer.is_none());
        settled(&mut test);
        test.click(at);
        assert!(!test.app.wall.is_open);
    }

    #[test]
    fn escape_closes_one_thing_at_a_time() {
        let mut test = opened(flood(WINDOW));
        test.app.now_open = true;
        test.app.open_drawer(Drawer::Queue);
        test.app.profile_menu_open = true;
        settled(&mut test);
        let state = |test: &TestApp| [test.app.profile_menu_open, test.app.drawer.is_some(), test.app.now_open, test.app.wall.is_open];
        for wanted in [[false, true, true, true], [false, false, true, true], [false, false, false, true], [false; 4], [false; 4]] {
            test.frame(vec![escape()]);
            assert_eq!(state(&test), wanted);
            settled(&mut test);
        }
        let mut test = opened(flood(WINDOW));
        test.app.dialog = Some(Dialog::Create { text: String::new() });
        settled(&mut test);
        test.frame(vec![escape()]);
        assert!(test.app.dialog.is_none() && test.app.wall.is_open, "a dialog comes first");
    }

    #[test]
    fn going_somewhere_closes_the_wall() {
        let ctrl_f = |test: &mut TestApp| {
            test.frame(vec![Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND }]);
        };
        let in_nav = |test: &mut TestApp, label: &str| {
            let nav = place(test, "nav");
            let at = settled(test).texts(label).into_iter().find(|word| nav.contains(word.center())).unwrap().center();
            test.click(at);
        };
        type Way<'a> = (&'a str, &'a dyn Fn(&mut TestApp), fn(&TestApp) -> bool);
        let ways: [Way; 9] = [
            ("Home", &|test| in_nav(test, "Home"), |test| test.app.view == Page::Playlists && test.app.open_playlist.is_none()),
            ("Search", &|test| in_nav(test, "Search"), |test| test.app.view == Page::Search),
            ("a playlist", &|test| in_nav(test, "Evening"), |test| test.app.open_playlist.as_ref().is_some_and(|open| open.uuid == "Evening")),
            ("Ctrl + F", &ctrl_f, |test| test.app.view == Page::Search),
            ("an artist", &|test| {
                let artist = only(&settled(test), "Artist 2").center();
                test.click(artist);
            }, |test| test.app.view == Page::Artist),
            ("back", &|test| {
                test.app.history.push(Loc::Search);
                test.press(place(test, "wall").center(), PointerButton::Extra1);
            }, |test| test.app.view == Page::Search),
            ("forward", &|test| {
                test.app.forward_history.push(Loc::Search);
                test.press(place(test, "wall").center(), PointerButton::Extra2);
            }, |test| test.app.view == Page::Search),
            ("back without a history", &|test| {
                test.press(place(test, "wall").center(), PointerButton::Extra1);
            }, |test| test.app.view == Page::Playlists && test.app.history.is_empty()),
            ("the Rewind that is the page already", &|test| {
                test.app.today = || (2026, 12);
                test.app.view = Page::Rewind;
                test.app.profile_menu_open = true;
                let entry = settled(test).containing(" Rewind").last().expect("the Rewind is in the menu").center();
                test.click(entry);
            }, |test| test.app.view == Page::Rewind && test.app.rewind_loading),
        ];
        for (way, go, is_there) in ways {
            let mut test = opened(flood(WINDOW));
            go(&mut test);
            assert!(!test.app.wall.is_open && is_there(&test), "{way}");
            settled(&mut test);
            assert_eq!(test.app.wall.t, 0.0, "{way}");
        }

        let mut test = opened(board(WINDOW));
        ctrl_f(&mut test);
        assert!(!test.app.wall.is_open, "the search field is in the view");
        settled(&mut test);
        test.frame(vec![Event::Text("neon".into())]);
        assert_eq!(test.app.search_query, "neon");
    }

    #[test]
    fn a_search_from_before_does_not_close_the_wall() {
        let mut test = flood(WINDOW);
        test.app.search_query = "neon".into();
        test.app.search_pending = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        test.app.open_wall(WallKind::Playlists);
        settled(&mut test);
        assert!(test.app.wall.is_open);
    }

    #[test]
    fn the_wall_goes_with_the_account_and_the_look_of_winamp() {
        let mut test = opened(flood(WINDOW));
        test.app.logout();
        assert!(!test.app.wall.is_open && test.app.wall.t == 0.0);
        settled(&mut test);

        let mut test = opened(flood(WINDOW));
        let ctx = test.ctx.clone();
        test.app.enter_winamp(&ctx);
        assert!(!test.app.wall.is_open && test.app.wall.t == 0.0);

        let mut test = opened(flood(WINDOW));
        test.pick(read(BOARD).unwrap());
        test.wait_for_fonts();
        let drawn = settled(&mut test);
        assert!(test.app.wall.is_open);
        let title = on_wall(&test, &drawn, "Playlists");
        assert!(title.height() < 40.0 && title.top() > place(&test, "tools").bottom(), "in the size of the new theme: {title:?}");
    }

    #[test]
    fn the_detail_view_lies_over_the_wall() {
        let mut test = opened(flood(WINDOW));
        let f = || Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        test.frame(vec![f()]);
        assert!(test.app.now_open && test.app.wall.is_open);
        assert!(!settled(&mut test).contains("New playlist"));
        test.press(place(&test, "controls").center(), PointerButton::Extra1);
        assert!(test.app.wall.is_open, "nobody sees it, so nobody means it");
        test.frame(vec![f()]);
        assert!(!test.app.now_open && test.app.wall.is_open);
        assert!(settled(&mut test).contains("New playlist"));
    }

    #[test]
    fn what_is_loaded_ahead_is_the_same_below_the_wall() {
        let beside = |cover: &str| {
            format!("columns = [\"1fr\", \"300\"]\nrows = [\"300\", \"1fr\", \"88\", \"44\"]\nlayout = \"content cover\\ncontent lyrics\\ncontrols controls\\nsettings settings\"\n[main.content]\nrows = \"text\"\n[main.cover]\n{cover}")
        };
        let new_song = |test: &mut TestApp| {
            test.app.current = Some(song(9));
            test.app.queue = (1..=10).map(song).collect();
            test.app.queue_index = 8;
        };
        type Start<'a> = &'a dyn Fn() -> TestApp;
        type Change<'a> = &'a dyn Fn(&mut TestApp);
        let cases: [(&str, Start, Change, &str); 5] = [
            ("a new song in Flood", &|| flood(WINDOW), &new_song, "cover/10/750"),
            ("a new song beside a flat cover", &|| themed(&beside("size = 300")), &new_song, "cover/9/750"),
            ("a new song beside a cover with effects", &|| themed(&beside("size = 300\neffects = true")), &new_song, "cover/9/750"),
            ("a new song beside a small cover", &|| themed(&beside("size = 100")), &new_song, "info 9"),
            ("a longer list", &|| flood(WINDOW), &|test| test.open_songs(100), "cover/60/160"),
        ];
        for (case, start, change, one_of_them) in cases {
            let loaded = |has_wall: bool| {
                let mut test = start();
                test.open_songs(40);
                settled(&mut test);
                if has_wall {
                    test = opened(test);
                    assert!(["cover", "lyrics"].iter().all(|name| place(&test, "wall").expand(0.5).contains_rect(place(&test, name))), "{case}");
                }
                asked(&mut test);
                change(&mut test);
                settled(&mut test);
                let loads = asked(&mut test).into_iter().filter_map(|cmd| match cmd {
                    Cmd::Image(url) => Some(url),
                    Cmd::LoadTrackInfo { track_id } => Some(format!("info {track_id}")),
                    _ => None,
                });
                loads.collect::<std::collections::BTreeSet<String>>()
            };
            let without = loaded(false);
            assert!(without.iter().any(|load| load.contains(one_of_them)), "{case}: {without:?}");
            assert_eq!(loaded(true), without, "{case}");
        }
    }

    #[test]
    fn the_buttons_of_a_narrow_head_do_not_lie_on_each_other() {
        for window in [vec2(90.0, 300.0), vec2(120.0, 120.0), vec2(150.0, 300.0), vec2(240.0, 300.0)] {
            let mut test = flood(window);
            test.app.downloads.sign_in(1);
            let mut test = opened(test);
            let drawn = settled(&mut test);
            let wall = place(&test, "wall");
            let buttons: Vec<Pos2> = [icons::PLUS, icons::ARROW_SQUARE_IN, icons::DOWNLOAD_SIMPLE, icons::X]
                .iter()
                .flat_map(|icon| drawn.texts(icon))
                .map(|icon| icon.center())
                .filter(|at| wall.contains(*at))
                .collect();
            for (i, one) in buttons.iter().enumerate() {
                for other in &buttons[i + 1..] {
                    let apart = (*one - *other).abs().max_elem();
                    assert!(apart > crate::ui::PLAIN_BUTTON - 2.0, "{one:?} and {other:?} in {window:?}");
                }
            }
            let close = drawn.texts(icons::X).into_iter().find(|close| wall.contains(close.center())).unwrap();
            let button = |pressed| Event::PointerButton { pos: close.center(), button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            // At once, because egui would lay the tooltip over a button in the smallest window.
            test.frame(vec![Event::PointerMoved(close.center()), button(true)]);
            test.frame(vec![button(false)]);
            assert!(!test.app.wall.is_open && test.app.dialog.is_none(), "in {window:?}");
        }
    }

    #[test]
    fn the_heart_on_the_wall_does_not_fill_the_font_texture() {
        for (height, pixels_per_point) in [(2160.0, 1.0), (1080.0, 2.0), (1400.0, 3.0)] {
            let mut test = flood(vec2(1800.0, height));
            test.pixels_per_point = pixels_per_point;
            let mut test = opened(test);
            let mut sizes = std::collections::BTreeSet::new();
            for width in 1200..1800 {
                test.window.x = width as f32;
                let drawn = test.frame(vec![]);
                let of_heart = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                    Shape::Text(text) if text.galley.text() == icons::HEART => Some(text.galley.job.sections[0].format.font_id.size),
                    _ => None,
                });
                sizes.insert((of_heart.fold(0.0, f32::max) * pixels_per_point) as u32);
            }
            let largest = *sizes.last().unwrap();
            assert!((130..=200).contains(&largest) && sizes.len() < 10, "{sizes:?} pixels in a window {height} high");
        }
    }

    #[test]
    fn the_page_below_the_wall_gets_no_clicks() {
        for opens in [false, true] {
            let mut test = fading();
            test.open_songs(40);
            test.app.playlists = lists(60);
            settled(&mut test);
            let page = place(&test, "content");
            test.app.open_wall(WallKind::Playlists);
            if opens {
                test.step = 0.01;
                test.frame(vec![]);
            } else {
                settled(&mut test);
            }
            asked(&mut test);
            let gap = pos2(page.left() + tiles(place(&test, "cover").right() - page.left(), WINDOW.y).1 + 9.0, page.top() + 200.0);
            for button in [PointerButton::Primary, PointerButton::Secondary] {
                let drawn = test.press(gap, button);
                assert!(!drawn.contains("Add to queue"), "the menu of a song");
            }
            assert_eq!(test.app.current.as_ref().map(|song| song.id), Some(2));
            assert!(test.app.wall.is_open && test.app.open_playlist.as_ref().is_some_and(|open| open.uuid == "Morning"));
            assert!(!asked(&mut test).iter().any(|cmd| matches!(cmd, Cmd::LoadPlaylist { .. })));

            test.step = 0.1;
            let first = scroll_of(&mut test, "List 1");
            test.step = 0.01;
            turn_wheel(&mut test, gap, 60.0);
            test.step = 0.1;
            let moved = first - scroll_of(&mut test, "List 1");
            assert!((moved - 60.0).abs() < 1.0, "it moved by {moved}");
            test.app.close_wall();
            let drawn = settled(&mut test);
            only(&drawn, "Song 1");
        }
    }

    #[test]
    fn a_button_of_the_page_is_dead_while_the_wall_opens() {
        let mut test = fading();
        let refresh = only(&settled(&mut test), "Refresh").center();
        let reloads = |test: &mut TestApp| {
            asked(test);
            test.click(refresh);
            asked(test).iter().any(|cmd| matches!(cmd, Cmd::LoadUser))
        };
        assert!(reloads(&mut test));
        test.step = 0.01;
        test.app.open_wall(WallKind::Playlists);
        test.frame(vec![]);
        assert!(!reloads(&mut test) && test.app.wall.t < 1.0);
    }

    #[test]
    fn a_wheel_turned_while_the_wall_opens_does_not_scroll_the_page() {
        let mut test = fading();
        test.open_songs(40);
        let before = only(&settled(&mut test), "Song 3").top();
        let at = place(&test, "content").center();
        test.app.open_wall(WallKind::Playlists);
        test.step = 0.005;
        test.frame(vec![Event::PointerMoved(at)]);
        test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -200.0), modifiers: Modifiers::NONE }]);
        for _ in 0..30 {
            test.frame(vec![]);
        }
        assert!(test.app.wall.t < 1.0, "it is still on its way");
        test.step = 0.1;
        settled(&mut test);
        test.app.close_wall();
        assert_eq!(only(&settled(&mut test), "Song 3").top(), before);
    }

    #[test]
    fn a_closing_wall_leaves_the_clicks_to_the_page() {
        let mut test = fading();
        test.open_songs(4);
        test.app.playlists = lists(40);
        let song = only(&settled(&mut test), "Song 4").center();
        let mut test = opened(test);
        let drawn = settled(&mut test);
        let head = ["New playlist", "Import"].map(|label| on_wall(&test, &drawn, label).center());
        test.app.close_wall();
        test.step = 0.01;
        test.frame(vec![]);
        for button in head {
            test.click(button);
            assert!(test.app.dialog.is_none() && test.app.view == Page::Playlists, "the head still takes clicks");
        }
        let drawn = test.press(song, PointerButton::Secondary);
        assert!(test.app.wall.t > 0.0, "it can still be seen");
        assert!(drawn.contains("Add to queue"), "the menu of the song");
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some("Morning"));
    }

    #[test]
    fn a_field_clicked_while_the_wall_closes_keeps_the_keyboard() {
        let mut test = flood(WINDOW);
        test.open_songs(4);
        let field = settled(&mut test).containing("Filter songs")[0].center();
        let mut test = opened(test);
        test.app.close_wall();
        test.step = 0.05;
        while test.app.wall.t > 0.1 {
            test.frame(vec![]);
        }
        test.step = 0.001;
        test.click(field);
        assert!(test.app.wall.t > 0.0, "the wall is already gone");
        asked(&mut test);
        let volume = test.app.cfg.volume;
        for (key_of, letter) in [(Key::F, "f"), (Key::M, "m"), (Key::Space, " ")] {
            test.frame(vec![key(key_of, Modifiers::NONE), Event::Text(letter.into())]);
        }
        test.step = 0.1;
        settled(&mut test);
        test.frame(vec![Event::Text("d".into())]);
        assert_eq!(test.app.list_filter, "fm d");
        assert!(!test.app.now_open && test.app.cfg.volume == volume, "a letter was a shortcut");
        assert!(asked(&mut test).is_empty());
    }

    #[test]
    fn only_the_tile_with_the_keyboard_is_marked() {
        let mut test = opened(flood(WINDOW));
        let covers = ["Morning", "Evening"].map(|name| cover_of(&mut test, name));
        let marks = |test: &mut TestApp| {
            let drawn = settled(test);
            let mark = |clipped: &ClippedShape| match &clipped.shape {
                Shape::Rect(shape) if shape.stroke.width == 2.0 && shape.stroke_kind == StrokeKind::Outside => Some(shape.rect),
                _ => None,
            };
            drawn.shapes.iter().filter_map(mark).collect::<Vec<_>>()
        };
        assert!(marks(&mut test).is_empty());
        for (name, cover) in ["Morning", "Evening"].into_iter().zip(covers) {
            presses(&mut test, Modifiers::NONE, name);
            let marked = marks(&mut test);
            assert!(marked.len() == 1 && (marked[0].center() - cover.center()).length() < 1.0, "{name}: {marked:?} for {cover:?}");
        }
    }

    #[test]
    fn a_thousand_playlists_draw_only_what_can_be_seen() {
        let mut test = flood(WINDOW);
        test.open_songs(4);
        settled(&mut test);
        asked(&mut test);
        test.app.wall = Wall { is_open: true, t: 1.0, ..Default::default() };
        test.app.playlists = lists(1000);
        let mut seen = std::collections::BTreeSet::new();
        for scrolled in [0.0, 20_000.0] {
            if scrolled > 0.0 {
                let at = place(&test, "wall").center();
                turn_wheel(&mut test, at, scrolled);
            }
            asked(&mut test);
            test.app.requested.clear();
            let drawn = test.frame(vec![]);
            let wall = place(&test, "wall");
            let (per_row, _) = tiles(place(&test, "cover").right() - place(&test, "content").left(), WINDOW.y);
            // The place in the grid: the liked songs come first.
            let visible: Vec<usize> = squares(&drawn).iter().filter(|cover| cover.intersect(wall).is_positive()).map(|cover| cover.top() as usize).collect();
            let names: Vec<usize> = (1..=1000).filter(|n| drawn.texts(&format!("List {n}")).iter().any(|text| wall.contains(text.center()))).collect();
            assert!(!names.is_empty() && visible.len() <= 8 * per_row, "{} covers are drawn", visible.len());
            let rows = (names[0] / per_row).saturating_sub(2)..=names[names.len() - 1] / per_row + 2;
            let covers: Vec<usize> = asked(&mut test).iter().filter_map(|cmd| match cmd {
                Cmd::Image(url) => url.strip_prefix("https://covers.test/")?.parse().ok(),
                _ => None,
            }).collect();
            assert!(names.iter().all(|n| covers.contains(n)), "{names:?} are seen, {covers:?} asked for");
            assert!(covers.iter().all(|n| rows.contains(&(n / per_row))), "{covers:?} for the rows {rows:?}");
            let before_and_after = [names[0].saturating_sub(per_row).max(1), names[names.len() - 1] + per_row];
            assert!(before_and_after.iter().all(|n| covers.contains(n)), "{before_and_after:?} of {covers:?}");
            seen.insert(names[0]);
        }
        assert_eq!(seen.len(), 2, "it did not scroll");
    }

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    /// Presses Tab and answers what a screen reader says to the new place.
    fn tab(test: &mut TestApp, modifiers: Modifiers) -> Option<String> {
        // Between two frames, egui answers `read_response` from the one before the last.
        let drawn = [test.frame(vec![key(Key::Tab, modifiers)]), test.frame(vec![]), test.frame(vec![]), test.frame(vec![])];
        drawn.iter().flat_map(|drawn| &drawn.events).find_map(|event| match event {
            OutputEvent::FocusGained(info) => info.label.clone(),
            _ => None,
        })
    }

    /// What of the thing with the keyboard can be seen, and where it lies in the window.
    fn focused(test: &TestApp) -> Option<(Rect, Rect)> {
        let id = test.ctx.memory(|memory| memory.focused())?;
        test.ctx.read_response(id).map(|response| (response.interact_rect, response.rect))
    }

    fn presses(test: &mut TestApp, modifiers: Modifiers, until: &str) -> Vec<String> {
        let mut names = Vec::new();
        for _ in 0..400 {
            names.extend(tab(test, modifiers));
            if names.last().is_some_and(|name| name == until) {
                return names;
            }
        }
        panic!("\"{until}\" is not reached: {names:?}");
    }

    #[test]
    fn tab_walks_through_the_whole_wall() {
        for window in [WINDOW, vec2(1000.0, 560.0), vec2(480.0, 900.0)] {
            let mut test = opened(flood(window));
            test.app.playlists = lists(100);
            settled(&mut test);
            let names: Vec<String> = (1..=100).map(|n| format!("List {n}")).collect();
            let is_seen = |test: &TestApp, name: &str| {
                let (seen, whole) = focused(test).unwrap();
                assert!((seen.height() - whole.height()).abs() < 5.0 && place(test, "wall").contains_rect(seen), "{name}: {seen:?} of {whole:?}");
            };

            presses(&mut test, Modifiers::NONE, "List 1");
            is_seen(&test, "List 1");
            for name in &names[1..] {
                assert_eq!(tab(&mut test, Modifiers::NONE).as_ref(), Some(name), "{window:?}");
                is_seen(&test, name);
            }
            for name in names[..99].iter().rev() {
                assert_eq!(tab(&mut test, Modifiers::SHIFT).as_ref(), Some(name), "{window:?}, back");
                is_seen(&test, name);
            }

            // Held down, one press comes in every frame.
            for _ in 0..30 {
                test.frame(vec![key(Key::Tab, Modifiers::NONE)]);
            }
            for _ in 0..20 {
                test.frame(vec![key(Key::Tab, Modifiers::SHIFT)]);
            }
            test.frame(vec![]);
            assert_eq!(tab(&mut test, Modifiers::NONE).as_deref(), Some("List 12"), "{window:?}, held down");

            test.frame(vec![key(Key::Enter, Modifiers::NONE)]);
            assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some("p12"), "{window:?}");
        }
    }

    #[test]
    fn the_keyboard_stays_on_a_tile_that_is_scrolled_away() {
        let mut test = opened(flood(WINDOW));
        test.app.playlists = lists(100);
        settled(&mut test);
        presses(&mut test, Modifiers::NONE, "List 3");
        let at = place(&test, "wall").center();
        turn_wheel(&mut test, at, 2500.0);
        assert!(!focused(&test).unwrap().0.is_positive(), "it can still be seen");

        test.frame(vec![key(Key::Enter, Modifiers::NONE)]);
        assert!(test.app.wall.is_open && test.app.open_playlist.is_none(), "a tile opens that nobody sees");
        settled(&mut test);
        assert!(focused(&test).unwrap().0.is_positive(), "it comes back into view");

        turn_wheel(&mut test, at, 2500.0);
        assert_eq!(tab(&mut test, Modifiers::NONE).as_deref(), Some("List 4"));
        assert!(focused(&test).unwrap().0.is_positive());
        test.frame(vec![key(Key::Enter, Modifiers::NONE)]);
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some("p4"));
    }

    #[test]
    fn a_tile_and_its_play_button_have_names() {
        let mut test = opened(flood(WINDOW));
        let cover = cover_of(&mut test, "Evening");
        test.frame(vec![Event::PointerMoved(play_button(cover))]);
        presses(&mut test, Modifiers::NONE, "Evening");
        assert_eq!(tab(&mut test, Modifiers::NONE).as_deref(), Some("Play Evening"));
        (test.app.playing_from, test.app.playing) = (Some("Evening".into()), true);
        assert_eq!(tab(&mut test, Modifiers::SHIFT).as_deref(), Some("Evening"));
        assert_eq!(tab(&mut test, Modifiers::NONE).as_deref(), Some("Pause Evening"));
    }

    #[test]
    fn a_moving_wall_and_the_page_below_it_take_no_keys() {
        for closes in [false, true] {
            for flows in [true, false] {
                let case = format!("closes {closes}, flows {flows}");
                let mut test = if flows { flood(WINDOW) } else { fading() };
                test.app.playlists = lists(40);
                settled(&mut test);
                let page = place(&test, "content");
                let on_page = |test: &TestApp| focused(test).is_some_and(|(seen, _)| page.contains(seen.center()));
                if closes {
                    test = opened(test);
                }
                for _ in 0..80 {
                    if on_page(&test) {
                        break;
                    }
                    tab(&mut test, Modifiers::NONE);
                }
                assert!(on_page(&test), "{case}");
                if closes {
                    test.app.close_wall();
                } else {
                    test.app.open_wall(WallKind::Playlists);
                }
                test.step = if flows { 0.05 } else { 0.02 };
                for _ in 0..5 {
                    test.frame(vec![]);
                }
                test.step = 0.0005;
                asked(&mut test);

                let mut reached = 0;
                for _ in 0..80 {
                    test.app.wall.t = 0.5;
                    test.frame(vec![key(Key::Enter, Modifiers::NONE)]);
                    test.frame(vec![key(Key::Tab, Modifiers::NONE)]);
                    while focused(&test).is_some() && !on_page(&test) {
                        test.frame(vec![key(Key::Tab, Modifiers::NONE)]);
                    }
                    reached += usize::from(on_page(&test));
                }
                assert!(test.app.wall.t > 0.0 && test.app.wall.t < 1.0 && reached > 5, "{case}: {}, {reached}", test.app.wall.t);
                assert!(test.app.wall.is_open != closes && test.app.open_playlist.is_none() && test.app.dialog.is_none(), "{case}");
                assert!(!asked(&mut test).iter().any(|cmd| matches!(cmd, Cmd::LoadPlaylist { .. } | Cmd::LoadUser)), "{case}");

                if !closes {
                    test.frame(vec![escape()]);
                    assert!(!test.app.wall.is_open, "{case}");
                }
                test.step = 0.1;
                settled(&mut test);
                assert_eq!(test.app.wall.t, 0.0);
                for _ in 0..60 {
                    if on_page(&test) {
                        break;
                    }
                    tab(&mut test, Modifiers::NONE);
                }
                assert!(on_page(&test), "{case}: the page has the keyboard again");
                test.frame(vec![key(Key::Enter, Modifiers::NONE)]);
            }
        }
    }

    #[test]
    fn the_nav_keeps_the_keyboard_while_the_wall_moves() {
        let mut test = flood(WINDOW);
        let nav = place(&test, "nav");
        let on_nav = |test: &TestApp| focused(test).is_some_and(|(seen, _)| nav.contains(seen.center()));
        while !on_nav(&test) {
            tab(&mut test, Modifiers::NONE);
        }
        let before = focused(&test);
        halfway(&mut test, 0.5);
        assert!(on_nav(&test) && focused(&test) == before);
        test.step = 0.1;
        settled(&mut test);
        assert!(focused(&test) == before);
    }

    #[test]
    fn a_covered_group_takes_no_keys() {
        let text = "columns = [\"1fr\", \"300\"]\nrows = [\"1fr\", \"88\", \"44\"]\nlayout = \"content art\\ncontrols controls\\nsettings settings\"\n[main.art]\nlayout = \"cover\"\nclick = \"detail\"";
        let mut test = opened(themed(text));
        assert!(place(&test, "wall").contains_rect(place(&test, "cover")));
        for _ in 0..60 {
            tab(&mut test, Modifiers::NONE);
            let art = Id::new(("click", "art"));
            assert!(test.ctx.memory(|memory| memory.focused()) != Some(art), "the group below the wall has the keyboard");
        }
        test.app.close_wall();
        settled(&mut test);
        assert!(test.ctx.read_response(Id::new(("click", "art"))).is_some());
    }

    #[test]
    fn an_open_wall_leaves_no_hole_of_what_it_covers() {
        let mut test = flood(WINDOW);
        test.app.playlists = lists(60);
        let mut urls: Vec<String> = test.app.playlists.iter().filter_map(Playlist::cover_url).collect();
        urls.extend(song(2).cover_url(320));
        urls.extend(song(2).cover_url(750));
        for url in urls {
            let texture = test.ctx.load_texture(url.clone(), ColorImage::new([1, 1], Color32::RED), TextureOptions::LINEAR);
            test.app.textures.insert(&url, texture, 4);
        }
        settled(&mut test);
        let holes = |test: &TestApp| test.app.flooded.holes.iter().map(|hole| hole.rect.intersect(hole.clip)).filter(|hole| hole.is_positive()).collect::<Vec<_>>();
        let cover = place(&test, "cover");
        let is_cover = |hole: &Rect| (hole.center() - cover.center()).length() < 1.0;
        assert!(holes(&test).iter().any(is_cover));

        let mut test = opened(test);
        let pointer = place(&test, "wall").center();
        turn_wheel(&mut test, pointer, 90.0);
        let drawn = test.frame(vec![]);
        let (wall, seen) = (place(&test, "wall"), holes(&test));
        assert!(!seen.iter().any(is_cover));
        let (per_row, side) = tiles(cover.right() - place(&test, "content").left(), WINDOW.y);
        assert!(seen.len() >= 2 * per_row && seen.iter().all(|hole| wall.contains_rect(*hole) && hole.width() <= side + 1.0), "{seen:?}");
        let head = on_wall(&test, &drawn, "New playlist");
        assert!(seen.iter().all(|hole| hole.top() > head.bottom()), "a cover that is scrolled away: {seen:?}");
        assert!(seen.iter().any(|hole| hole.height() < side - 5.0), "one that is cut: {seen:?}");
        assert!(!drawn.contains("Refresh"), "the page is still drawn");
    }

    /// The covers of the page, the large one and some playlists are there.
    fn with_pictures(mut test: TestApp) -> TestApp {
        test.app.playlists = lists(40);
        let mut urls: Vec<String> = test.app.playlists.iter().filter_map(Playlist::cover_url).collect();
        urls.extend(song(2).cover_url(320));
        urls.extend(song(2).cover_url(750));
        for url in urls {
            let texture = test.ctx.load_texture(url.clone(), ColorImage::new([1, 1], Color32::RED), TextureOptions::LINEAR);
            test.app.textures.insert(&url, texture, 4);
        }
        settled(&mut test);
        test
    }

    /// Moves the wall in small steps until it has come this far.
    fn halfway(test: &mut TestApp, t: f32) -> Drawn {
        test.step = 0.01;
        test.app.open_wall(WallKind::Playlists);
        for _ in 0..200 {
            let drawn = test.frame(vec![]);
            if test.app.wall.t >= t {
                return drawn;
            }
        }
        panic!("the wall stands at {}", test.app.wall.t);
    }

    /// Where the shaders draw, in the order of the shapes.
    fn callbacks(drawn: &Drawn) -> Vec<Rect> {
        drawn.shapes.iter().filter_map(|clipped| if let Shape::Callback(callback) = &clipped.shape { Some(callback.rect) } else { None }).collect()
    }

    fn seen_holes(holes: &[Hole]) -> Vec<Rect> {
        holes.iter().map(|hole| hole.rect.intersect(hole.clip)).filter(|hole| hole.is_positive()).collect()
    }

    #[test]
    fn the_wall_is_open_after_a_second() {
        let mut test = flood(WINDOW);
        settled(&mut test);
        for step in [0.01, 0.033, 0.066] {
            test.step = step;
            for opens in [true, false] {
                if opens { test.app.open_wall(WallKind::Playlists) } else { test.app.close_wall() }
                let goal = if opens { 1.0 } else { 0.0 };
                let mut seconds = 0.0;
                while test.app.wall.t != goal {
                    assert!(seconds < 1.3, "it stands at {}", test.app.wall.t);
                    test.frame(vec![]);
                    seconds += step;
                }
                assert!((0.9..=1.2).contains(&seconds), "{seconds} s in steps of {step}");
            }
        }

        halfway(&mut test, 0.4);
        for _ in 0..3 {
            for opens in [false, true] {
                let before = test.app.wall.t;
                if opens { test.app.open_wall(WallKind::Playlists) } else { test.app.close_wall() }
                test.frame(vec![]);
                let step = test.app.wall.t - before;
                assert!(step.abs() < 0.02 && (step > 0.0) == opens, "{step} at {before}");
            }
        }
    }

    #[test]
    fn a_hidden_window_or_a_slow_frame_does_not_make_the_wall_jump() {
        let mut test = flood(WINDOW);
        halfway(&mut test, 0.3);
        test.step = 3.0;
        let before = test.app.wall.t;
        test.frame(vec![]);
        assert!(test.app.wall.t > before && test.app.wall.t <= before + 0.2 + 1e-3, "{} after {before}", test.app.wall.t);
        test.app.window_hidden = true;
        test.step = 0.5;
        for _ in 0..8 {
            test.frame(vec![]);
        }
        assert_eq!(test.app.wall.t, 1.0);
    }

    #[test]
    fn a_moving_wall_has_two_floods_and_a_still_one_has_one() {
        let mut test = with_pictures(flood(WINDOW));
        let cover = place(&test, "cover");
        let is_cover = |hole: &Rect| (hole.center() - cover.center()).length() < 1.0;
        let still = |test: &mut TestApp, has_wall: bool| {
            let drawn = settled(test);
            assert_eq!(callbacks(&drawn), [Rect::from_min_size(Pos2::ZERO, WINDOW)], "one flood and no copy");
            let [(Side::Everywhere, holes)] = &test.app.flooded.sides[..] else { panic!("not one flood") };
            let holes = seen_holes(holes);
            assert!(!holes.is_empty() && holes.iter().any(is_cover) != has_wall, "{holes:?}");
        };
        still(&mut test, false);
        for closes in [false, true] {
            halfway(&mut test, 0.5);
            if closes {
                test.app.close_wall();
            }
            let drawn = test.frame(vec![]);
            let (wall, screen) = (place(&test, "wall"), Rect::from_min_size(Pos2::ZERO, WINDOW));
            assert_eq!(callbacks(&drawn), [wall, wall, screen, screen], "keep, curtain and two floods");
            let place_of = |text: &str| drawn.shapes.iter().position(|clipped| matches!(&clipped.shape, Shape::Text(shape) if shape.galley.text() == text)).unwrap();
            let copies: Vec<usize> = drawn.shapes.iter().enumerate().filter(|(_, clipped)| matches!(clipped.shape, Shape::Callback(_))).map(|(at, _)| at).collect();
            assert!(place_of("Refresh") < copies[0] && (copies[0]..copies[1]).contains(&place_of("New playlist")), "the page, its copy, the wall, the curtain");
            let [(Side::LeftOf(shore), of_wall), (Side::RightOf(same), of_page)] = &test.app.flooded.sides[..] else { panic!("not a flood on each side") };
            assert!(shore.area == wall && same.area == wall && shore.edge == same.edge && !shore.mirrored && !same.mirrored);
            let (of_wall, of_page) = (seen_holes(of_wall), seen_holes(of_page));
            assert!(of_wall.len() > 5 && of_wall.iter().all(|hole| wall.contains_rect(*hole) && !is_cover(hole)), "{of_wall:?}");
            assert!(of_page.iter().any(is_cover) && of_page.iter().all(|hole| !of_wall.contains(hole)), "{of_page:?}");
        }
        test.step = 0.1;
        test.app.open_wall(WallKind::Playlists);
        still(&mut test, true);
    }

    #[test]
    fn nothing_of_the_page_looks_out_from_under_a_moving_wall() {
        let mut test = flood(WINDOW);
        test.open_songs(40);
        settled(&mut test);
        let drawn = halfway(&mut test, 0.5);
        let wall = place(&test, "wall");
        // not song 2, which is in the big title too
        let is_song = |shape: &Shape| matches!(shape, Shape::Text(text) if ["Song 3", "Song 4"].contains(&text.galley.text()));
        let clips: Vec<Rect> = drawn.shapes.iter().filter(|clipped| is_song(&clipped.shape)).map(|clipped| clipped.clip_rect).collect();
        assert!(!clips.is_empty() && clips.iter().all(|clip| wall.contains_rect(*clip)), "{clips:?} in {wall:?}");
    }

    #[test]
    fn a_wall_comes_from_the_side_where_the_nav_is() {
        let flooded = |columns: &str, rows: &str, layout: &str| {
            let text = format!("format = 2\nname = \"Test\"\n[colors]\nrecipe = \"duo\"\n[main]\nbackground = \"flood\"\ncolumns = {columns}\nrows = {rows}\nlayout = \"{layout}\"\n");
            let mut test = TestApp::new(WINDOW);
            test.pick(read(&format!("{text}[main.nav]\nstyle = \"text\"\n")).unwrap_or_else(|problem| panic!("{problem}")));
            settled(&mut test);
            test
        };
        for (mut test, from_right) in [
            (flooded("[\"190\", \"1fr\"]", "[\"1fr\", \"88\"]", "nav content\\ncontrols controls"), false),
            (flooded("[\"1fr\", \"190\"]", "[\"1fr\", \"88\"]", "content nav\\ncontrols controls"), true),
            (flooded("[\"1fr\"]", "[\"300\", \"1fr\", \"88\"]", "nav\\ncontent\\ncontrols"), false),
        ] {
            halfway(&mut test, 0.05);
            let wall = place(&test, "wall");
            let Some((Side::LeftOf(Shore { edge, mirrored, .. }), _)) = test.app.flooded.sides.first() else { panic!("the wall does not flow") };
            assert_eq!(*mirrored, from_right);
            let start = if from_right { wall.right() } else { wall.left() };
            assert!(edge.iter().all(|x| (x - start).abs() < 40.0), "{edge:?} in {wall:?}");
        }
    }

    #[test]
    fn without_a_flood_the_wall_fades() {
        let own_flood = || {
            let mut test = TestApp::new(WINDOW);
            test.pick(read(crate::theme::read::FLOOD_TEXT).unwrap());
            test.wait_for_fonts();
            test.app.stage.painter.set_state(State::Works);
            settled(&mut test);
            test
        };
        let without_shaders = own_flood();
        without_shaders.app.flooded.painter.set_state(State::Failed);
        for mut test in [board(WINDOW), without_shaders] {
            settled(&mut test);
            test.step = 0.02;
            test.app.open_wall(WallKind::Playlists);
            for _ in 0..6 {
                assert_eq!(callbacks(&test.frame(vec![])), []);
            }
            assert!(test.app.wall.t > 0.3 && test.app.wall.t < 0.7, "{}", test.app.wall.t);
        }

        let mut test = own_flood();
        halfway(&mut test, 0.3);
        test.app.flooded.painter.fail_to_keep();
        let before = test.app.wall.t;
        let drawn = test.frame(vec![]);
        assert_eq!(callbacks(&drawn).len(), 1, "only the flood");
        assert!(matches!(test.app.flooded.sides[..], [(Side::Everywhere, _)]));
        let t = test.app.wall.t;
        assert!(t > before && t < before + 0.1, "{t} after {before}");
        assert_eq!(settled(&mut test).texts("New playlist").len(), 1);
    }

    #[test]
    fn calm_motion_has_a_straight_edge() {
        let edge_in = |motion: Motion| {
            let mut test = flood(WINDOW);
            test.app.cfg.motion = motion;
            settled(&mut test);
            halfway(&mut test, 0.5);
            let Some((Side::LeftOf(Shore { edge, .. }), _)) = test.app.flooded.sides.first() else { panic!("the wall does not flow") };
            *edge
        };
        let is_straight = |edge: [f32; EDGE_POINTS]| edge.iter().all(|x| *x == edge[0]);
        assert!(is_straight(edge_in(Motion::Calm)));
        assert!(!is_straight(edge_in(Motion::Full)));
    }

    #[test]
    fn clicks_and_the_wheel_go_to_what_can_be_seen() {
        for closes in [false, true] {
            let mut test = flood(WINDOW);
            test.open_songs(40);
            test.app.playlists = lists(60);
            settled(&mut test);
            halfway(&mut test, 0.5);
            if closes {
                test.app.close_wall();
            }
            test.step = 0.001;
            let drawn = test.frame(vec![]);
            let (wall, page) = (place(&test, "wall"), place(&test, "content"));
            let row = drawn.texts("Song 4").into_iter().next().unwrap().center().y;
            let (on_wall, on_page) = (pos2(page.left() + 30.0, row), pos2(page.right() - 180.0, row));
            assert!(on_wall.x < wall.center().x - 40.0 && on_page.x > wall.center().x + 40.0);

            let drawn = test.press(on_page, PointerButton::Secondary);
            assert!(drawn.contains("Play next"), "the menu of the song");
            test.frame(vec![escape()]);
            let first = |drawn: &Drawn, text: &str| drawn.texts(text)[0].top();
            let before = test.frame(vec![]);
            // egui's smooth scrolling takes longer than the wall may move here
            let mut turn = |at: Pos2| {
                let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -40.0), modifiers: Modifiers::NONE };
                test.step = 0.01;
                for events in std::iter::once(vec![Event::PointerMoved(at), wheel]).chain((0..30).map(|_| vec![])) {
                    test.app.wall.t = 0.5;
                    test.frame(events);
                }
                test.step = 0.001;
                test.frame(vec![])
            };
            let after = turn(on_page);
            assert!(first(&before, "Song 4") - first(&after, "Song 4") > 20.0, "the page scrolls");
            assert_eq!(first(&turn(on_wall), "Song 4"), first(&after, "Song 4"), "the page stays");

            let drawn = test.press(on_wall, PointerButton::Secondary);
            assert!(drawn.contains("Edit details") && !drawn.contains("Play next"), "the menu of the playlist");
        }
    }

    /// The wall stands still in the middle: a point on it and one on the page, in the row of song 4.
    fn both_sides(test: &mut TestApp) -> (Pos2, Pos2) {
        test.open_songs(40);
        test.app.playlists = lists(60);
        settled(test);
        halfway(test, 0.5);
        test.step = 0.0001;
        let drawn = test.frame(vec![]);
        let (row, page) = (only(&drawn, "Song 4").center().y, place(test, "content"));
        (pos2(page.left() + 30.0, row), pos2(page.right() - 180.0, row))
    }

    #[test]
    fn an_open_menu_stays_when_the_pointer_leaves_the_wall() {
        let mut test = flood(WINDOW);
        let (on_wall, on_page) = both_sides(&mut test);
        assert!(test.press(on_wall, PointerButton::Secondary).contains("Edit details"));
        for at in [on_page, on_wall, on_page] {
            test.frame(vec![Event::PointerMoved(at)]);
            assert!(test.frame(vec![]).contains("Edit details"), "the menu is gone at {at}");
        }
        assert!(!test.app.wall.has_pointer);

        // the menu reaches over the edge, and the song's row lies below it
        test.app.wall.t = 0.1;
        let entry = test.frame(vec![]).containing("Edit details")[0].center();
        test.frame(vec![Event::PointerMoved(entry)]);
        assert!(!test.app.wall.has_pointer, "the entry lies over the wall");
        test.click(entry);
        assert!(test.app.dialog.is_some(), "the entry took no click");
        assert!(test.app.current.as_ref().is_some_and(|track| track.id == 2) && test.app.wall.is_open, "the page took it");
    }

    #[test]
    fn what_cannot_be_seen_of_the_wall_has_no_tooltip() {
        let mut test = flood(WINDOW);
        settled(&mut test);
        halfway(&mut test, 1.0);
        let import = only(&settled(&mut test), "Import").center();
        let hint = "Make a TIDAL playlist";
        let rest = |test: &mut TestApp, t: f32| {
            test.frame(vec![Event::PointerMoved(import)]);
            for _ in 0..200 {
                test.app.wall.t = t;
                test.frame(vec![]);
            }
            test.app.wall.t = t;
            let drawn = test.frame(vec![]);
            !drawn.containing(hint).is_empty()
        };
        assert!(rest(&mut test, 1.0), "the visible button has none");
        assert!(!rest(&mut test, 0.1), "a button that cannot be seen has one");
        assert!(!test.app.wall.has_pointer);
    }

    #[test]
    fn a_tap_hits_nothing_that_cannot_be_seen() {
        for (closes, on_page) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut test = flood(WINDOW);
            let sides = both_sides(&mut test);
            let at = if on_page { sides.1 } else { sides.0 };
            if closes {
                test.app.close_wall();
            }
            test.frame(vec![Event::PointerGone]);
            test.frame(vec![]);
            let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved(at), button(true)]);
            test.frame(vec![button(false)]);
            let drawn = test.frame(vec![Event::PointerGone]);
            let (of_playlist, of_song) = (drawn.contains("Edit details"), drawn.contains("Play next"));
            assert!(of_playlist != on_page && !of_song, "closes {closes}, on_page {on_page}: playlist {of_playlist}, song {of_song}");
        }
    }

    #[test]
    fn the_copy_of_the_page_goes_when_no_wall_moves() {
        let mut test = flood(WINDOW);
        settled(&mut test);
        let own = |test: &mut TestApp| callbacks(&test.frame(vec![])).len();
        let usual = own(&mut test);
        test.app.flooded.painter.hold_page();
        assert_eq!(own(&mut test), usual + 1, "nothing frees it");

        halfway(&mut test, 0.5);
        test.app.flooded.painter.hold_page();
        assert_eq!(own(&mut test), 4, "it is needed");
        test.pick(read(BOARD).unwrap());
        assert_eq!(own(&mut test), 1, "nothing frees it in another design");
    }

    #[test]
    fn a_wall_that_moves_survives_what_happens_meanwhile() {
        let mut test = flood(WINDOW);
        let edge = |test: &TestApp| match test.app.flooded.sides.first() {
            Some((Side::LeftOf(Shore { area, edge, .. }), _)) => (edge[64] - area.left()) / area.width(),
            _ => panic!("the wall does not flow"),
        };
        test.app.cfg.motion = Motion::Calm;
        settled(&mut test);
        halfway(&mut test, 0.5);
        let before = edge(&test);
        test.window = vec2(1000.0, 650.0);
        test.frame(vec![]);
        assert!((edge(&test) - before).abs() < 0.03, "{} after {before}", edge(&test));
        (test.app.queue_index, test.app.current, test.app.position) = (2, Some(song(3)), 0.0);
        test.frame(vec![]);
        assert!((edge(&test) - before).abs() < 0.06);

        test.app.now_open = true;
        assert!(callbacks(&test.frame(vec![])).len() < 4 && test.app.wall.t == 1.0);
        test.app.now_open = false;
        test.frame(vec![]);
        assert!(matches!(test.app.flooded.sides[..], [(Side::Everywhere, _)]));

        test.app.close_wall();
        test.frame(vec![]);
        test.pick(read(BOARD).unwrap());
        let drawn = test.frame(vec![]);
        assert_eq!(callbacks(&drawn), []);
    }

    #[test]
    fn a_moving_wall_is_drawn_as_often_as_the_screen_shows_it() {
        for (motion, gaps) in [(Motion::Full, 0.0..0.001), (Motion::Calm, 0.0166..0.04)] {
            let mut test = flood(WINDOW);
            test.app.cfg.motion = motion;
            let gap = halfway(&mut test, 0.3).repaint.as_secs_f32();
            assert!(gaps.contains(&gap), "{motion:?}: {gap}");
        }
    }

    #[test]
    fn a_wall_that_fades_comes_and_goes_in_a_quarter_of_a_second() {
        let mut test = board(WINDOW);
        test.app.playing = false;
        settled(&mut test);
        test.step = 0.02;
        test.app.open_wall(WallKind::Playlists);
        let mut before = 0.0;
        for frame in 1..=14 {
            let drawn = test.frame(vec![]);
            let t = test.app.wall.t;
            assert!(t > before || t == 1.0, "{t} after {before}");
            assert!(t < 1.0 || frame >= 11, "open after {frame} frames");
            assert!(t == 1.0 || drawn.repaint.as_secs_f32() < 0.05);
            before = t;
        }
        assert_eq!(before, 1.0);
        let drawn = settled(&mut test);
        assert!(drawn.repaint.as_secs_f32() > 0.2, "an open wall is still drawn all the time: {:?}", drawn.repaint);
        test.app.close_wall();
        for _ in 0..5 {
            test.frame(vec![]);
        }
        let middle = test.app.wall.t;
        assert!(middle > 0.2 && middle < 0.8);
        test.app.open_wall(WallKind::Playlists);
        test.frame(vec![]);
        assert!(test.app.wall.t > middle && test.app.wall.t < middle + 0.2, "it turns around where it is");
    }

    #[test]
    fn the_open_playlist_is_heavier_and_the_playing_one_has_bars() {
        let mut test = flood(WINDOW);
        test.open_songs(3);
        test.app.playing_from = Some("Evening".into());
        let mut test = opened(test);
        let drawn = test.frame(vec![]);
        let wall = place(&test, "wall");
        let font = |label: &str| drawn.shapes.iter().find_map(|clipped| match &clipped.shape {
            Shape::Text(text) if text.galley.text() == label && wall.contains(text.pos) => Some(text.galley.job.sections[0].format.font_id.family.clone()),
            _ => None,
        }).unwrap();
        assert_eq!(font("Morning"), crate::ui::strong_family());
        assert_ne!(font("Evening"), crate::ui::strong_family());
        let mut bars = |name: &str| {
            let cover = cover_of(&mut test, name);
            let drawn = test.frame(vec![]);
            drawn.shapes.iter().filter(|clipped| matches!(&clipped.shape, Shape::Rect(bar) if bar.rect.width() < 5.0 && cover.contains_rect(bar.rect))).count()
        };
        assert_eq!(bars("Evening"), 5);
        assert_eq!(bars("Morning"), 0);
    }

    #[test]
    fn an_empty_wall_says_why() {
        let mut test = flood(WINDOW);
        test.app.playlists.clear();
        let mut test = opened(test);
        assert!(settled(&mut test).contains("You have no playlists yet"));
        test.app.playlists_loading = true;
        let drawn = settled(&mut test);
        assert!(drawn.contains("Loading playlists…") && !drawn.contains("You have no playlists yet"));
        test.app.playlists_loading = false;
        test.app.offline = true;
        assert!(settled(&mut test).contains("Nothing is downloaded yet"));
        test.app.offline = false;
        test.app.downloads.sign_in(1);
        test.app.library_downloads = true;
        assert!(settled(&mut test).contains("Nothing is downloaded yet"));
        test.app.library_downloads = false;
        test.app.playlists = lists(1);
        let drawn = settled(&mut test);
        assert!(!drawn.contains("yet") && !drawn.contains("Loading"));
    }

    #[test]
    fn the_wall_fits_in_every_window() {
        let long = "All the songs that I wanted to hear again before the end of the year".repeat(3);
        let names = [long.as_str(), "", "🎧 🌊", "أغاني الصيف", "夜に駆ける", "two\nlines"];
        for window in [WINDOW, vec2(1920.0, 1080.0), vec2(960.0, 600.0), vec2(700.0, 500.0), vec2(480.0, 800.0), vec2(480.0, 300.0)] {
            for (theme, mut test) in [("Flood", flood(window)), ("Board", board(window))] {
                test.app.downloads.sign_in(1);
                test.app.playlists = names.iter().map(|name| Playlist { uuid: format!("u{name}"), title: (*name).into(), ..Default::default() }).collect();
                let mut test = opened(test);
                let drawn = settled(&mut test);
                let wall = place(&test, "wall");
                let texts: Vec<(String, Rect)> = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                    Shape::Text(text) if wall.expand(4.0).contains_rect(clipped.clip_rect) => Some((text.galley.text().to_owned(), text.visual_bounding_rect().intersect(clipped.clip_rect))),
                    _ => None,
                }).filter(|(_, rect)| rect.is_positive()).collect();
                assert!(texts.len() >= 4, "{theme} in {window:?}: {texts:?}");
                for (i, (text, rect)) in texts.iter().enumerate() {
                    assert!(rect.right() <= wall.right() + 0.5 && rect.left() >= wall.left() - 0.5, "{theme} in {window:?}: {text:?} at {rect:?} leaves {wall:?}");
                    for (other, over) in &texts[i + 1..] {
                        let shared = rect.intersect(*over);
                        assert!(!(shared.width() > 1.0 && shared.height() > 1.0), "{theme} in {window:?}: {text:?} and {other:?} lie on each other");
                    }
                }
                let close = drawn.texts(icons::X);
                let close = close.iter().find(|close| wall.contains_rect(**close)).unwrap_or_else(|| panic!("{theme} in {window:?}: nothing closes the wall"));
                test.click(close.center());
                assert!(!test.app.wall.is_open, "{theme} in {window:?}");
            }
        }
    }

    #[test]
    fn a_button_of_the_app_leaves_close_free() {
        // Controls this narrow have no room for a menu.
        let mut test = themed("columns = [\"56\", \"1fr\"]\nrows = [\"1fr\", \"60\"]\nlayout = \"nav content\\ncontrols .\"\n[main.controls]\nbuttons = [\"play\"]");
        for window in [WINDOW, vec2(480.0, 300.0)] {
            test.window = window;
            test.app.wall = Wall::default();
            test.app.open_wall(WallKind::Playlists);
            let drawn = settled(&mut test);
            let (more, close) = (only(&drawn, icons::DOTS_THREE), only(&drawn, icons::X));
            assert!(!more.expand(10.0).intersects(close), "{more:?}, {close:?}");
            test.click(close.center());
            assert!(!test.app.wall.is_open, "in {window:?}");
        }
    }

    #[test]
    fn only_the_open_wall_is_heavier_in_the_nav() {
        for (kind, name) in [(WallKind::Playlists, "Playlists"), (WallKind::Mixes, "Mixes"), (WallKind::Artists, "Artists")] {
            let mut test = with_mixes(WINDOW);
            test.app.open_wall(kind);
            let drawn = settled(&mut test);
            let nav = place(&test, "nav");
            let heavy: Vec<String> = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                Shape::Text(text) if nav.contains(text.pos) && text.galley.job.sections[0].format.font_id.family == crate::ui::strong_family() => Some(text.galley.text().to_owned()),
                _ => None,
            }).collect();
            assert_eq!(heavy, [name]);
        }
    }

    const MIXES: [&str; 5] = ["Daily Mix 1", "Daily Mix 2", "Daily Mix 3", "Daily Mix 4", "Daily Mix 5"];

    fn with_mixes(window: Vec2) -> TestApp {
        let mut test = flood(window);
        test.app.home = home_sections();
        test
    }

    fn with_open_mixes(mut test: TestApp) -> TestApp {
        in_nav::choose(&mut test, "Mixes");
        settled(&mut test);
        assert_eq!((test.app.wall.t, test.app.wall.kind), (1.0, WallKind::Mixes));
        test
    }

    fn walls_texts(test: &TestApp, drawn: &Drawn) -> Vec<String> {
        let wall = place(test, "wall");
        let is_there = |text: &Rect| wall.contains(text.center());
        let texts = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
            Shape::Text(text) if is_there(&text.visual_bounding_rect()) => Some(text.galley.text().to_owned()),
            _ => None,
        });
        texts.filter(|text| text.chars().any(char::is_alphanumeric)).collect()
    }

    #[test]
    fn the_wall_of_mixes_shows_the_mixes() {
        let mut test = with_mixes(WINDOW);
        test.app.downloads.sign_in(1);
        // The filter of the library has no say here.
        test.app.library_downloads = true;
        let mut test = with_open_mixes(test);
        let drawn = settled(&mut test);
        assert_eq!(walls_texts(&test, &drawn), [&["Mixes", "Close"], &MIXES[..]].concat());
    }

    #[test]
    fn every_section_of_mixes_counts_and_each_mix_once() {
        let mut test = with_mixes(WINDOW);
        let mix = |id: &str| Playlist { uuid: format!("mix:{id}"), title: format!("Mix {id}"), ..Default::default() };
        let album = Playlist { uuid: "album:1".into(), title: "An album".into(), ..Default::default() };
        test.app.home = vec![("a".into(), vec![mix("b"), mix("a")]), ("b".into(), vec![album]), ("c".into(), vec![]), ("d".into(), vec![mix("a"), mix("c")])];
        assert_eq!(test.app.mixes().iter().map(|mix| mix.title.as_str()).collect::<Vec<_>>(), ["Mix b", "Mix a", "Mix c"]);
    }

    fn with_artists(window: Vec2) -> TestApp {
        let mut test = flood(window);
        let followed = |(id, name): (u64, &str)| Saved { added: None, list: Artist { id, name: name.into(), picture: None }.as_list() };
        test.app.saved = [(9, "zoe"), (7, "Marlow"), (8, "alex")].map(followed).into();
        test.app.settle_saved();
        test
    }

    #[test]
    fn the_word_opens_the_wall_of_artists() {
        let mut test = with_artists(WINDOW);
        // The filter of the library has no say here.
        test.app.downloads.sign_in(1);
        test.app.library_downloads = true;
        let tops = ["Mixes", "Artists", "Settings"].map(|label| in_nav::entry(&mut test, label).top());
        assert!(tops.is_sorted_by(|a, b| a < b), "{tops:?}");
        in_nav::choose(&mut test, "Artists");
        settled(&mut test);
        assert_eq!((test.app.wall.t, test.app.wall.kind), (1.0, WallKind::Artists));
        let drawn = settled(&mut test);
        assert_eq!(walls_texts(&test, &drawn), ["Artists", "Close", "alex", "Marlow", "zoe"]);

        // Round pictures, in a theme with square corners too, with the name in the middle below.
        let name = on_wall(&test, &drawn, "Marlow");
        let picture = drawn.shapes.iter().find_map(|clipped| match &clipped.shape {
            Shape::Rect(shape) if shape.rect.width() > 45.0 && shape.rect.bottom() < name.center().y && (shape.rect.center().x - name.center().x).abs() < 1.0 => Some(shape.clone()),
            _ => None,
        });
        let picture = picture.unwrap_or_else(|| panic!("no picture above {name:?}"));
        assert!((f32::from(picture.corner_radius.nw) - picture.rect.width() / 2.0).abs() <= 1.0, "{:?} on {:?}", picture.corner_radius, picture.rect);

        while test.commands.try_recv().is_ok() {}
        let drawn = test.frame(vec![Event::PointerMoved(picture.rect.center())]);
        let play = drawn.texts(icons::PLAY).into_iter().map(|play| play.center()).find(|play| picture.rect.contains(*play));
        test.click(play.expect("a button to play"));
        assert!(std::iter::from_fn(|| test.commands.try_recv().ok()).any(|cmd| matches!(cmd, Cmd::LoadPlaylist { uuid } if uuid == "artist:7")));
        assert!(matches!(&test.app.pending[..], [(list, PlAction::Play)] if list.uuid == "artist:7"));

        test.click(picture.rect.left_center() + vec2(20.0, 0.0));
        assert_eq!((test.app.view == Page::Artist, test.app.current_artist, test.app.wall.is_open), (true, Some(7), false));
    }

    const ARTIST_NOTES: [&str; 4] =
        ["Loading artists…", "Artists need a connection.", "The artists could not be loaded.", "You do not follow any artists yet. Open the page of an artist and press Follow."];

    /// Which of the notes stands on the wall.
    #[track_caller]
    fn artist_note(test: &mut TestApp) -> Option<usize> {
        let drawn = settled(test);
        let there: Vec<usize> = (0..ARTIST_NOTES.len()).filter(|i| drawn.contains(ARTIST_NOTES[*i])).collect();
        assert!(there.len() <= 1 && drawn.contains("Try again") == (there == [2]), "{there:?}");
        there.first().copied()
    }

    fn with_open_artists() -> TestApp {
        let mut test = flood(WINDOW);
        test.app.offline_probe = std::time::Instant::now() + std::time::Duration::from_secs(600);
        in_nav::choose(&mut test, "Artists");
        test
    }

    #[test]
    fn the_wall_of_artists_says_why_it_is_empty() {
        let none_of = |kinds: &[SavedKind]| Ev::Saved(kinds.iter().map(|kind| (*kind, Vec::new())).collect(), 0);
        let failed = |is_refused| Ev::CheckFailed { what: "saved".into(), is_refused };
        let others = [SavedKind::Playlist, SavedKind::Mix, SavedKind::Album];
        for (what, events, wanted) in [
            ("nothing has come", vec![], 0),
            ("the look has failed", vec![failed(false)], 2),
            ("TIDAL refuses", vec![failed(true)], 2),
            ("only the artists are refused", vec![failed(true), none_of(&others)], 2),
            ("only the others have failed", vec![failed(false), none_of(&[SavedKind::Artist])], 3),
            ("the user could not be loaded", vec![Ev::HomeFailed, Ev::SavedUnknown], 2),
            ("only Home has failed", vec![Ev::HomeFailed], 0),
            ("there are none", vec![none_of(&SavedKind::ALL)], 3),
            ("there were none before the look failed", vec![none_of(&SavedKind::ALL), failed(false)], 3),
        ] {
            let mut test = with_open_artists();
            events.into_iter().for_each(|event| test.events.send(event).unwrap());
            assert_eq!(artist_note(&mut test), Some(wanted), "{what}");
            test.app.offline = true;
            assert_eq!(artist_note(&mut test), Some(if wanted == 3 { 3 } else { 1 }), "{what}, offline");
            test.app.saved = with_artists(WINDOW).app.saved;
            assert_eq!(artist_note(&mut test), None, "{what}");
            test.app.offline = false;
            test.app.logout();
            test.events.send(failed(false)).unwrap();
            test.frame(vec![]);
            assert_eq!(test.app.artists_load, HomeLoad::Waiting, "{what}: another account");
        }
    }

    #[test]
    fn a_kept_list_without_artists_is_known() {
        for (kept, wanted) in [(None, 1), (Some(Vec::<Saved>::new()), 3)] {
            let _cache = crate::cache::test_dir();
            if let Some(kept) = &kept {
                crate::cache::write(SavedKind::Artist.cache_name(), kept);
            }
            let mut test = with_open_artists();
            test.app.read_saved();
            test.app.offline = true;
            assert_eq!(artist_note(&mut test), Some(wanted), "{kept:?}");
        }
    }

    #[test]
    fn try_again_asks_once_for_the_artists() {
        let mut test = with_open_artists();
        let fails = |test: &mut TestApp| {
            test.events.send(Ev::CheckFailed { what: "saved".into(), is_refused: false }).unwrap();
            assert_eq!(artist_note(test), Some(2));
            asked(test);
        };
        for _ in 0..2 {
            fails(&mut test);
            let drawn = settled(&mut test);
            test.click(on_wall(&test, &drawn, "Try again").center());
            assert_eq!(artist_note(&mut test), Some(0));
            assert_eq!(asked(&mut test).iter().filter(|cmd| matches!(cmd, Cmd::CheckSaved)).count(), 1);
        }
        fails(&mut test);
        while test.app.net.send(Cmd::LoadFavorites) {}
        let drawn = settled(&mut test);
        test.click(on_wall(&test, &drawn, "Try again").center());
        assert_eq!(artist_note(&mut test), Some(2), "nobody takes the request");
    }

    #[test]
    fn of_five_hundred_artists_only_the_tiles_near_the_view_load_their_picture() {
        let mut test = flood(WINDOW);
        let followed = |id: u64| Saved { added: None, list: Artist { id, name: format!("Name {id:03}"), picture: Some(format!("pic-{id}")) }.as_list() };
        test.app.saved = (0..500).map(followed).collect();
        while test.commands.try_recv().is_ok() {}
        in_nav::choose(&mut test, "Artists");
        settled(&mut test);
        let asked = std::iter::from_fn(|| test.commands.try_recv().ok()).filter(|cmd| matches!(cmd, Cmd::Image(url) if url.contains("/images/pic/"))).count();
        assert!((1..60).contains(&asked), "{asked}");
    }

    #[test]
    fn the_other_entry_changes_the_wall_without_closing_it() {
        let mut test = opened(with_mixes(WINDOW));
        let tile = cover_of(&mut test, "Evening").center();
        test.frame(vec![Event::PointerMoved(tile)]);
        settled(&mut test);
        assert!(test.app.pointed.is_some());
        in_nav::choose(&mut test, "Mixes");
        let state = |test: &TestApp| (test.app.wall.is_open, test.app.wall.t, test.app.wall.kind);
        assert_eq!(state(&test), (true, 1.0, WallKind::Mixes));
        in_nav::choose(&mut test, "Playlists");
        assert_eq!(state(&test), (true, 1.0, WallKind::Playlists));
        in_nav::choose(&mut test, "Mixes");
        in_nav::choose(&mut test, "Mixes");
        assert!(!test.app.wall.is_open);

        let mut test = with_mixes(WINDOW);
        halfway(&mut test, 0.5);
        let t = test.app.wall.t;
        test.app.open_wall(WallKind::Mixes);
        assert_eq!((test.app.wall.t, test.app.wall.fades), (t, false), "it flows on from where it is");
        test.app.close_wall();
        test.app.open_wall(WallKind::Playlists);
        assert_eq!(state(&test), (true, t, WallKind::Playlists), "a closing wall turns around");
    }

    #[test]
    fn another_wall_forgets_what_was_aimed_at() {
        let mut test = opened(with_mixes(WINDOW));
        let tile = cover_of(&mut test, "Evening").center();
        test.frame(vec![Event::PointerMoved(tile)]);
        presses(&mut test, Modifiers::NONE, "Evening");
        let state = |test: &TestApp| [test.app.pointed.is_some(), test.app.wall.aimed.0.is_some(), test.app.wall.focused.is_some()];
        assert_eq!(state(&test), [true; 3]);
        test.app.open_wall(WallKind::Playlists);
        assert_eq!(state(&test), [true; 3], "it is the same wall");
        test.app.open_wall(WallKind::Mixes);
        assert_eq!(state(&test), [false; 3]);
    }

    #[test]
    fn each_wall_keeps_its_scroll() {
        let mut test = with_mixes(WINDOW);
        test.app.playlists = lists(60);
        let mut test = opened(test);
        let first = cover_of(&mut test, "List 1").top();
        let at = place(&test, "wall").center();
        turn_wheel(&mut test, at, 300.0);
        let scrolled = cover_of(&mut test, "List 20").top();
        in_nav::choose(&mut test, "Mixes");
        assert_eq!(cover_of(&mut test, "Daily Mix 1").top(), first);
        in_nav::choose(&mut test, "Playlists");
        assert_eq!(cover_of(&mut test, "List 20").top(), scrolled);
        turn_wheel(&mut test, at, -300.0);
        assert_eq!(cover_of(&mut test, "List 1").top(), first);
    }

    #[test]
    fn the_filter_of_the_library_does_not_move_the_mixes() {
        let mut test = flood(WINDOW);
        test.app.downloads.sign_in(1);
        let mixes = lists(60).into_iter().map(|mix| Playlist { uuid: format!("mix:{}", mix.uuid), ..mix });
        test.app.home = vec![("Mixes for you".into(), mixes.collect())];
        let mut test = with_open_mixes(test);
        let at = place(&test, "wall").center();
        turn_wheel(&mut test, at, 300.0);
        let scrolled = cover_of(&mut test, "List 20").top();
        test.app.library_downloads = true;
        assert_eq!(cover_of(&mut test, "List 20").top(), scrolled);
    }

    #[test]
    fn a_mix_opens_from_the_wall() {
        let mut test = with_open_mixes(with_mixes(WINDOW));
        let cover = cover_of(&mut test, "Daily Mix 2");
        test.click(play_button(cover));
        assert!(matches!(&test.app.pending[..], [(mix, PlAction::Play)] if mix.uuid == "mix:demo2") && test.app.wall.is_open);
        let menu = test.press(cover.center(), PointerButton::Secondary);
        assert!(menu.contains("Open") && !menu.contains("Edit details") && !menu.contains("Delete"));
        test.frame(vec![escape()]);
        settled(&mut test);
        test.click(cover.left_top() + Vec2::splat(20.0));
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some("mix:demo2"));
        assert!(!test.app.wall.is_open);
    }

    const NOTES: [&str; 4] = ["Loading mixes…", "Mixes need a connection.", "The mixes could not be loaded.", "No mixes yet. TIDAL makes them from what you listen to."];

    #[test]
    fn the_wall_of_mixes_says_why_it_is_empty() {
        for (load, offline, wanted) in [
            (HomeLoad::Waiting, false, 0),
            (HomeLoad::Waiting, true, 0),
            (HomeLoad::Failed, true, 1),
            (HomeLoad::Failed, false, 2),
            (HomeLoad::Done, false, 3),
            (HomeLoad::Done, true, 3),
        ] {
            let mut test = with_open_mixes(flood(WINDOW));
            (test.app.home_load, test.app.offline) = (load, offline);
            test.app.offline_probe = std::time::Instant::now() + std::time::Duration::from_secs(600);
            let drawn = settled(&mut test);
            assert_eq!(NOTES.map(|note| drawn.contains(note)), std::array::from_fn(|i| i == wanted), "{load:?}, offline: {offline}");
            assert_eq!(drawn.contains("Try again"), wanted == 2, "{load:?}, offline: {offline}");
        }
    }

    #[test]
    fn try_again_asks_once() {
        let mut test = with_open_mixes(flood(WINDOW));
        test.events.send(Ev::HomeFailed).unwrap();
        let drawn = settled(&mut test);
        assert_eq!(test.app.home_load, HomeLoad::Failed);
        asked(&mut test);
        test.click(on_wall(&test, &drawn, "Try again").center());
        settled(&mut test);
        assert_eq!(asked(&mut test).iter().filter(|cmd| matches!(cmd, Cmd::LoadHome)).count(), 1);
        assert_eq!(test.app.home_load, HomeLoad::Waiting);

        test.events.send(Ev::Home(home_sections())).unwrap();
        let drawn = settled(&mut test);
        assert_eq!(test.app.home_load, HomeLoad::Done);
        on_wall(&test, &drawn, "Daily Mix 1");
        test.app.logout();
        assert_eq!(test.app.home_load, HomeLoad::Waiting);
        test.events.send(Ev::HomeFailed).unwrap();
        settled(&mut test);
        assert_eq!(test.app.home_load, HomeLoad::Waiting, "an answer after the sign-out belongs to nobody");
    }

    #[test]
    fn try_again_stays_if_nobody_takes_the_request() {
        let mut test = with_open_mixes(flood(WINDOW));
        test.events.send(Ev::HomeFailed).unwrap();
        settled(&mut test);
        while test.app.net.send(Cmd::LoadFavorites) {}
        for (is_full, expected) in [(true, (0, HomeLoad::Failed)), (false, (1, HomeLoad::Waiting))] {
            let drawn = settled(&mut test);
            let again = on_wall(&test, &drawn, "Try again").center();
            test.click(again);
            let asked = asked(&mut test).iter().filter(|cmd| matches!(cmd, Cmd::LoadHome)).count();
            assert_eq!((asked, test.app.home_load), expected, "full: {is_full}");
        }
    }

    #[test]
    fn a_pointed_mix_shows_what_home_says_about_it() {
        let list = |uuid: &str, count, description: Option<&str>| Playlist { uuid: uuid.into(), title: uuid.into(), number_of_tracks: count, description: description.map(str::to_owned), ..Default::default() };
        let artists = Some("Neon Orchard and more");
        for (uuid, count, description, note) in [
            ("mix:1", None, artists, "Neon Orchard and more"), ("mix:1", None, None, ""), ("mix:1", Some(7), artists, "7 songs"),
            ("own", None, artists, ""), ("own", Some(7), artists, "7 songs"),
        ] {
            assert_eq!(super::Pointed::new(&list(uuid, count, description)).note, note, "{uuid}, {count:?}, {description:?}");
        }
        let creator = Some(crate::model::PlaylistCreator { id: None, name: Some("Neon Orchard".into()) });
        assert_eq!(super::Pointed::new(&Playlist { creator, ..list("album:1", None, None) }).note, "Neon Orchard");
        let mut test = with_open_mixes(with_mixes(WINDOW));
        let drawn = point_at(&mut test, "Daily Mix 2");
        assert_eq!(["title", "artist"].map(|name| texts_in(&test, &drawn, name)), [["Daily Mix 2"], ["Kite Harbor, Glass Meridian and more"]]);
    }

    #[test]
    fn known_mixes_are_shown_whatever_the_state() {
        for load in [HomeLoad::Waiting, HomeLoad::Failed] {
            let mut test = with_open_mixes(with_mixes(WINDOW));
            (test.app.home_load, test.app.offline) = (load, true);
            let drawn = settled(&mut test);
            assert_eq!(walls_texts(&test, &drawn), [&["Mixes", "Close"], &MIXES[..]].concat(), "{load:?}");
        }
    }

    #[test]
    fn the_wall_of_mixes_fits_in_every_window() {
        for window in [WINDOW, vec2(960.0, 600.0), vec2(640.0, 400.0), vec2(480.0, 300.0), vec2(150.0, 300.0)] {
            for load in [HomeLoad::Failed, HomeLoad::Done] {
                let mut test = flood(window);
                test.app.home_load = load;
                test.app.open_wall(WallKind::Mixes);
                let drawn = settled(&mut test);
                let wall = place(&test, "wall");
                let close = drawn.texts(icons::X).into_iter().find(|close| wall.contains_rect(*close)).unwrap_or_else(|| panic!("{window:?}: nothing closes it"));
                test.click(close.center());
                assert!(!test.app.wall.is_open, "{window:?}");
            }
        }
    }

    #[test]
    fn tab_reaches_every_mix() {
        let mut test = with_open_mixes(with_mixes(WINDOW));
        let names = presses(&mut test, Modifiers::NONE, "Daily Mix 5");
        assert!(MIXES.iter().all(|mix| names.iter().any(|name| name == mix)), "{names:?}");
    }

    #[test]
    fn the_liked_songs_come_first_on_the_wall() {
        let mut test = opened(flood(WINDOW));
        let covers = ["Liked Songs", "Morning", "Evening"].map(|name| cover_of(&mut test, name));
        assert!(covers.windows(2).all(|two| two[0].right() < two[1].left() && two[0].top() == two[1].top()), "{covers:?}");
        test.click(covers[0].left_top() + Vec2::splat(20.0));
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some(LIKED_UUID));
    }

    /// Three playlists with 128 songs, one song and nobody knows how many.
    fn counted(mut test: TestApp) -> TestApp {
        let list = |title: &str, count| Playlist { uuid: title.into(), title: title.into(), number_of_tracks: count, ..Default::default() };
        test.app.playlists = vec![list("Many", Some(128)), list("Single", Some(1)), list("Unknown", None)];
        test
    }

    fn point_at(test: &mut TestApp, name: &str) -> Drawn {
        let at = cover_of(test, name).center();
        test.frame(vec![Event::PointerMoved(at)]);
        settled(test)
    }

    /// Every text in the area of the element `name`, which some themes leave out when it is empty.
    fn texts_in(test: &TestApp, drawn: &Drawn, name: &str) -> Vec<String> {
        let Some((_, area)) = test.app.rects.places.iter().find(|(own, _)| own == name) else { return vec![] };
        let area = area.expand(2.0);
        let text = |clipped: &ClippedShape| match &clipped.shape {
            Shape::Text(text) if !text.galley.text().is_empty() && area.intersect(clipped.clip_rect).contains(text.visual_bounding_rect().center()) => {
                Some(text.galley.text().to_owned())
            }
            _ => None,
        };
        drawn.shapes.iter().filter_map(text).collect()
    }

    #[test]
    fn pointing_at_a_tile_names_it_below() {
        for (theme, start) in [("Flood", flood as fn(Vec2) -> TestApp), ("Board", board)] {
            for has_song in [true, false] {
                let mut test = counted(start(WINDOW));
                if !has_song {
                    test.app.current = None;
                }
                let mut test = opened(test);
                let song = if has_song { ("Song 2", vec!["Artist 2"]) } else { ("Nothing playing", vec![]) };
                let shown = |test: &TestApp, drawn: &Drawn| (texts_in(test, drawn, "title"), texts_in(test, drawn, "artist"));
                let drawn = settled(&mut test);
                assert_eq!(shown(&test, &drawn), (vec![song.0.into()], song.1.iter().map(|name| (*name).to_owned()).collect()), "{theme}");
                for (name, note) in [("Many", vec!["128 songs"]), ("Single", vec!["1 song"]), ("Unknown", vec![])] {
                    let drawn = point_at(&mut test, name);
                    assert_eq!(shown(&test, &drawn), (vec![name.to_owned()], note.iter().map(|note| (*note).to_owned()).collect()), "{theme}, {has_song}");
                }
                test.frame(vec![Event::PointerGone]);
                let drawn = settled(&mut test);
                assert_eq!(shown(&test, &drawn).0, [song.0], "{theme}: the mouse has left");

                point_at(&mut test, "Many");
                test.app.close_wall();
                let drawn = test.frame(vec![]);
                assert_eq!(shown(&test, &drawn).0, [song.0], "{theme}: the wall closes");
            }
        }
    }

    #[test]
    fn a_tile_is_named_in_a_window_opened_again() {
        let mut test = opened(counted(flood(WINDOW)));
        let at = cover_of(&mut test, "Many").center();
        test.step = 0.01;
        test.frame(vec![Event::PointerMoved(at)]);
        assert!(test.app.wall.aimed.0.is_some() && test.app.pointed.is_none());
        // the window comes back below the pointer
        test.reopen(|_| {});
        test.frame(vec![Event::PointerMoved(at)]);
        test.wait_for_fonts();
        settled(&mut test);
        assert_eq!(test.app.pointed.as_ref().map(|pointed| pointed.title.as_str()), Some("Many"));
    }

    #[test]
    fn what_a_tile_names_is_no_link() {
        for name in ["title", "artist"] {
            let mut test = opened(counted(flood(WINDOW)));
            let drawn = point_at(&mut test, "Many");
            let shown = if name == "title" { "Many" } else { "128 songs" };
            let cell = place(&test, name);
            let at = drawn.texts(shown).into_iter().find(|text| cell.contains(text.center())).unwrap().center();
            // Faster than the song comes back.
            test.step = 0.005;
            test.frame(vec![Event::PointerMoved(at)]);
            assert_eq!(test.app.pointed.as_ref().map(|pointed| pointed.title.as_str()), Some("Many"));
            test.click(at);
            assert!(test.app.open_playlist.is_none() && test.app.view == Page::Playlists, "{name}");
        }
    }

    #[test]
    fn the_detail_view_and_what_nobody_sees_name_the_song() {
        let mut test = opened(counted(flood(WINDOW)));
        point_at(&mut test, "Many");
        test.app.now_open = true;
        let drawn = test.frame(vec![]);
        assert!(!drawn.contains("Many") && drawn.contains("Song 2"));

        let mut test = flood(WINDOW);
        let (on_wall, on_page) = both_sides(&mut test);
        for (at, is_seen) in [(on_page, false), (on_wall, true)] {
            for _ in 0..30 {
                test.step = 0.01;
                test.app.wall.t = 0.5;
                test.frame(vec![Event::PointerMoved(at)]);
            }
            assert_eq!(test.app.pointed.is_some(), is_seen, "at {at}");
        }

        let mut test = counted(themed("rows = [\"1fr\", \"88\", \"44\"]\nlayout = \"content\\ncontrols\\nsettings\""));
        test = opened(test);
        assert!(!point_at(&mut test, "Many").contains("128 songs"), "a design without title and artist has no place for it");
    }

    #[test]
    fn the_menu_of_a_tile_keeps_its_name_below() {
        let mut test = opened(counted(flood(WINDOW)));
        let at = cover_of(&mut test, "Many").center();
        test.press(at, PointerButton::Secondary);
        let entry = settled(&mut test).containing("Edit details")[0].center();
        test.frame(vec![Event::PointerMoved(entry)]);
        let drawn = settled(&mut test);
        assert_eq!(texts_in(&test, &drawn, "title"), ["Many"]);
    }

    #[test]
    fn a_long_name_does_not_move_the_wall_away_from_the_mouse() {
        let design = "columns = [\"auto\", \"1fr\"]\nrows = [\"1fr\", \"88\", \"44\"]\nlayout = \"title content\\ncontrols controls\\nsettings settings\"";
        let mut test = themed(design);
        let long = "All the songs that I wanted to hear again before the end of the year";
        test.app.playlists = vec![Playlist { uuid: "long".into(), title: long.into(), ..Default::default() }];
        let mut test = opened(test);
        let at = on_wall(&test, &settled(&mut opened(themed(design))), "Playlists");
        let wall = place(&test, "wall");
        let tile = cover_of(&mut test, "Liked Songs").right() + super::GAP + 20.0;
        test.frame(vec![Event::PointerMoved(pos2(tile, at.bottom() + 60.0))]);
        settled(&mut test);
        assert_eq!(test.app.pointed.as_ref().map(|pointed| pointed.title.as_str()), Some(long));
        assert_eq!(place(&test, "wall"), wall);
    }

    #[test]
    fn running_over_the_wall_draws_few_sizes() {
        let mut test = flood(WINDOW);
        test.app.playlists = lists(60);
        let mut test = opened(test);
        let covers = squares(&settled(&mut test));
        let wall = place(&test, "wall");
        let covers: Vec<Rect> = covers.into_iter().filter(|cover| wall.contains_rect(*cover)).collect();
        assert!(covers.len() > 10, "{covers:?}");
        let texture = |test: &TestApp| test.ctx.fonts(|fonts| std::sync::Arc::as_ptr(&fonts.texture_atlas()) as usize);
        let (mut emptied, mut before) = (0, texture(&test));
        test.step = 1.0 / 60.0;
        for n in 0..60 {
            let drawn = test.frame(vec![Event::PointerMoved(covers[n % covers.len()].center())]);
            assert_eq!(texts_in(&test, &drawn, "title"), ["Song 2"], "tile {n}");
            emptied += usize::from(std::mem::replace(&mut before, texture(&test)) != before);
        }
        let mut shown = Vec::new();
        for _ in 0..10 {
            let drawn = test.frame(vec![]);
            emptied += usize::from(std::mem::replace(&mut before, texture(&test)) != before);
            shown.extend(texts_in(&test, &drawn, "title"));
        }
        assert!(shown[3] == "Song 2" && shown[9].starts_with("List "), "a tenth of a second later: {shown:?}");
        assert!(emptied <= 1, "the font texture was emptied {emptied} times");
    }

    #[test]
    fn a_mouse_that_rests_on_a_tile_wakes_a_paused_app() {
        let mut test = opened(counted(flood(WINDOW)));
        test.app.playing = false;
        for _ in 0..40 {
            settled(&mut test);
        }
        let at = cover_of(&mut test, "Many").center();
        let mut next = test.frame(vec![Event::PointerMoved(at)]).repaint;
        let mut rested = 0.0;
        while test.app.pointed.is_none() && rested < 2.0 {
            test.step = next.as_secs_f64().clamp(0.001, 2.0) as _;
            rested += next.as_secs_f64().clamp(0.001, 2.0);
            next = test.frame(vec![]).repaint;
        }
        assert!(rested < 0.15, "named after {rested} seconds");
    }

    fn keep(test: &mut TestApp, name: &str, songs: std::ops::RangeInclusive<u64>) {
        test.app.downloads.sign_in(1);
        test.app.downloads.keep(Collection { kind: "playlist".into(), id: name.into(), title: name.into(), cover: None, tracks: songs.map(song).collect() });
    }

    fn choose(test: &mut TestApp, name: &str, entry: &str) {
        let at = cover_of(test, name).center();
        test.press(at, PointerButton::Secondary);
        let drawn = settled(test);
        let label = drawn.containing(&format!("  {entry}")).last().copied().unwrap_or_else(|| panic!("no \"{entry}\" in the menu"));
        test.click(label.center());
        settled(test);
    }

    fn answer(test: &mut TestApp, name: &str, songs: impl IntoIterator<Item = u64>) {
        test.events.send(Ev::PlaylistTracks { uuid: name.into(), tracks: songs.into_iter().map(song).collect(), stamp: None, whole: true, missing: Vec::new(), asked: 0 }).unwrap();
        test.frame(vec![]);
    }

    fn fail(test: &mut TestApp, name: &str) {
        test.events.send(Ev::TracksFailed { uuid: name.into(), message: "no route".into() }).unwrap();
        test.frame(vec![]);
    }

    fn queued(test: &TestApp) -> Vec<u64> {
        test.app.queue.iter().map(|track| track.id).collect()
    }

    fn toast(test: &TestApp) -> &str {
        test.app.toast.as_ref().map_or("", |(text, _)| text)
    }

    #[test]
    fn a_playlist_can_be_shuffled_queued_and_downloaded_from_its_menu() {
        for is_known in [true, false] {
            let start = || {
                let mut test = opened(flood(WINDOW));
                test.app.downloads.sign_in(1);
                if is_known {
                    keep(&mut test, "Evening", 11..=30);
                }
                asked(&mut test);
                test
            };
            let load = |test: &mut TestApp| {
                if !is_known {
                    assert!(asked(test).iter().any(|cmd| matches!(cmd, Cmd::LoadPlaylist { uuid } if uuid == "Evening")));
                    assert_eq!(queued(test), [1, 2, 3, 4], "before the songs are there");
                    answer(test, "Evening", 11..=30);
                }
                assert!(test.app.pending.is_empty());
            };
            let songs: Vec<u64> = (11..=30).collect();

            let mut starts = std::collections::BTreeSet::new();
            for _ in 0..6 {
                let mut test = start();
                test.app.dirty = false;
                choose(&mut test, "Evening", "Shuffle");
                load(&mut test);
                assert_eq!(queued(&test), songs);
                assert!(test.app.cfg.shuffle && test.app.shuffle_on() && test.app.dirty, "it stays on and is saved");
                assert_eq!(test.app.playing_from.as_deref(), Some("Evening"));
                assert_eq!(test.app.upcoming().len(), 19, "every other song comes after it");
                starts.insert(test.app.queue_index);
                assert!(test.app.wall.is_open);
            }
            assert!(starts.len() > 1, "always from {starts:?}");

            let mut test = start();
            choose(&mut test, "Evening", "Add to queue");
            load(&mut test);
            assert_eq!(queued(&test), [vec![1, 2, 3, 4], songs.clone()].concat());
            assert_eq!((test.app.current.as_ref().unwrap().id, toast(&test)), (2, "Added to queue"));

            let mut test = start();
            if is_known {
                choose(&mut test, "Evening", "Remove download");
                assert!(test.app.downloads.collections().is_empty());
                assert_eq!(toast(&test), "Download removed");
            } else {
                choose(&mut test, "Evening", "Download");
                load(&mut test);
                let kept = test.app.downloads.collection("playlist", "Evening").expect("it is kept");
                assert_eq!((kept.title.as_str(), kept.tracks.len()), ("Evening", 20));
                assert_eq!(toast(&test), "Downloading “Evening”");
            }
        }
    }

    #[test]
    fn songs_added_to_a_shuffled_queue_come_after_the_others() {
        let mut test = opened(flood(WINDOW));
        keep(&mut test, "Evening", 11..=30);
        test.app.toggle_shuffle();
        let before = test.app.upcoming();
        choose(&mut test, "Evening", "Add to queue");
        let after = test.app.upcoming();
        assert_eq!((after.len(), &after[..3]), (23, &before[..]));

        let mut test = opened(flood(WINDOW));
        keep(&mut test, "Evening", 11..=30);
        (test.app.queue, test.app.queue_index, test.app.current) = (Vec::new(), 0, None);
        choose(&mut test, "Evening", "Add to queue");
        assert_eq!((test.app.playing_from.as_deref(), queued(&test).len()), (Some("Evening"), 20), "an empty queue starts with it");
    }

    #[test]
    fn a_choice_that_waits_for_its_songs_does_not_outlive_its_reason() {
        let waiting = |entry: &str| {
            let mut test = opened(flood(WINDOW));
            test.app.downloads.sign_in(1);
            choose(&mut test, "Evening", entry);
            test
        };
        for entry in ["Shuffle", "Add to queue", "Download"] {
            let mut test = waiting(entry);
            fail(&mut test, "Morning");
            assert_eq!(toast(&test), "no route", "{entry}: another list");
            fail(&mut test, "Evening");
            assert_eq!(toast(&test), "Could not load “Evening”: no route", "{entry}");
            answer(&mut test, "Evening", 11..=30);
            assert_eq!(queued(&test), [1, 2, 3, 4], "{entry}: it has failed");

            let mut test = waiting(entry);
            answer(&mut test, "Evening", []);
            assert_eq!((queued(&test).len(), toast(&test)), (4, "“Evening” has no songs"), "{entry}");
            assert!(test.app.downloads.collections().is_empty() && !test.app.cfg.shuffle);

            let mut test = waiting(entry);
            test.app.logout();
            answer(&mut test, "Evening", 11..=30);
            assert!(test.app.queue.is_empty(), "{entry}: signed out");

            let mut test = waiting(entry);
            choose(&mut test, "Evening", "Delete");
            let button = settled(&mut test).texts("Delete").last().unwrap().center();
            test.click(button);
            assert!(test.app.playlists.iter().all(|playlist| playlist.uuid != "Evening"));
            answer(&mut test, "Evening", 11..=30);
            assert_eq!(queued(&test), [1, 2, 3, 4], "{entry}: deleted");
        }
    }

    fn lists_asked_for(test: &mut TestApp) -> Vec<String> {
        asked(test).into_iter().filter_map(|cmd| if let Cmd::LoadPlaylist { uuid } = cmd { Some(uuid) } else { None }).collect()
    }

    fn downloaded(test: &TestApp) -> Vec<String> {
        test.app.downloads.collections().iter().map(|kept| kept.title.clone()).collect()
    }

    fn signed_in() -> TestApp {
        let mut test = opened(flood(WINDOW));
        test.app.downloads.sign_in(1);
        asked(&mut test);
        test
    }

    #[test]
    fn downloads_and_queue_entries_wait_side_by_side() {
        let mut test = signed_in();
        for name in ["Evening", "Morning"] {
            for entry in ["Download", "Add to queue", "Add to queue"] {
                choose(&mut test, name, entry);
            }
        }
        assert_eq!(lists_asked_for(&mut test), ["Evening", "Morning"], "each list once");
        answer(&mut test, "Morning", 41..=42);
        assert_eq!((queued(&test), downloaded(&test)), (vec![1, 2, 3, 4, 41, 42], vec!["Morning".to_owned()]));
        answer(&mut test, "Evening", 11..=12);
        assert_eq!(queued(&test), [1, 2, 3, 4, 41, 42, 11, 12], "in the order they are loaded");
        assert_eq!(downloaded(&test).len(), 2);
        answer(&mut test, "Evening", 11..=12);
        assert_eq!(queued(&test).len(), 8, "only once");
    }

    #[test]
    fn of_play_and_shuffle_only_the_last_one_waits() {
        for first in ["Play", "Shuffle"] {
            for second in ["Play", "Shuffle"] {
                let mut test = signed_in();
                choose(&mut test, "Evening", "Download");
                choose(&mut test, "Evening", first);
                choose(&mut test, "Morning", second);
                answer(&mut test, "Evening", 11..=30);
                assert_eq!((queued(&test), downloaded(&test).len()), (vec![1, 2, 3, 4], 1), "{first}, {second}");
                answer(&mut test, "Morning", 41..=42);
                assert_eq!((queued(&test), test.app.cfg.shuffle), (vec![41, 42], second == "Shuffle"), "{first}, {second}");
            }
        }
    }

    #[test]
    fn choices_for_one_list_are_done_in_their_order() {
        for (entries, songs) in [(["Add to queue", "Play"], vec![11, 12]), (["Play", "Add to queue"], vec![11, 12, 11, 12])] {
            let mut test = signed_in();
            for entry in entries {
                choose(&mut test, "Evening", entry);
            }
            assert_eq!(lists_asked_for(&mut test), ["Evening"]);
            answer(&mut test, "Evening", 11..=12);
            assert_eq!(queued(&test), songs, "{entries:?}");
        }
    }

    #[test]
    fn a_choice_that_needs_no_waiting_leaves_the_others_alone() {
        for entry in ["Pause", "Remove download", "Add to queue"] {
            let mut test = signed_in();
            for waiting in ["Download", "Shuffle"] {
                choose(&mut test, "Evening", waiting);
            }
            keep(&mut test, "Morning", 41..=42);
            if entry == "Pause" {
                test.app.playing_from = Some("Morning".into());
            }
            choose(&mut test, "Morning", entry);
            answer(&mut test, "Evening", 11..=30);
            assert_eq!(test.app.playing_from.as_deref(), Some("Evening"), "{entry}");
            assert!(downloaded(&test).contains(&"Evening".into()), "{entry}");
        }

        let mut test = signed_in();
        choose(&mut test, "Evening", "Download");
        choose(&mut test, "Evening", "Add to queue");
        let evening = test.app.playlists[1].clone();
        test.app.apply_pl_action(evening, PlAction::Download(false));
        answer(&mut test, "Evening", 11..=12);
        assert_eq!((queued(&test), downloaded(&test).len()), (vec![1, 2, 3, 4, 11, 12], 0), "its own download does not wait any longer");
    }

    #[test]
    fn everything_that_waits_for_a_list_ends_with_it() {
        let waiting = || {
            let mut test = signed_in();
            for name in ["Evening", "Morning"] {
                choose(&mut test, name, "Download");
                choose(&mut test, name, "Add to queue");
            }
            test
        };
        let answer_all = |test: &mut TestApp| {
            answer(test, "Evening", 11..=12);
            answer(test, "Morning", 41..=42);
            (queued(test), downloaded(test).len())
        };
        let mut test = waiting();
        fail(&mut test, "Evening");
        assert_eq!(toast(&test), "Could not load “Evening”: no route");
        assert_eq!(answer_all(&mut test), (vec![1, 2, 3, 4, 41, 42], 1), "failed");

        let mut test = waiting();
        choose(&mut test, "Evening", "Delete");
        let button = settled(&mut test).texts("Delete").last().unwrap().center();
        test.click(button);
        assert_eq!(answer_all(&mut test), (vec![1, 2, 3, 4, 41, 42], 1), "deleted");

        let mut test = waiting();
        test.events.send(Ev::SessionExpired).unwrap();
        test.frame(vec![]);
        assert_eq!(answer_all(&mut test), (vec![], 0), "signed out");
    }

    #[test]
    fn other_music_by_hand_takes_the_place_of_a_list_that_waits() {
        type Step = (&'static str, bool, fn(&mut TestApp));
        fn at_first_song(test: &mut TestApp) {
            (test.app.queue_index, test.app.current, test.app.position) = (0, Some(song(1)), 1.0);
        }
        let steps: [Step; 13] = [
            ("a song", true, |test| test.app.apply_track_action(song(9), TrackAction::Play)),
            ("a list", true, |test| test.app.play_tracks(vec![song(8), song(9)], 0, None)),
            ("a song of the queue", true, |test| test.app.queue_jump(3)),
            ("next", true, |test| test.app.advance(false)),
            ("previous", true, |test| {
                test.app.position = 1.0;
                test.app.previous();
            }),
            ("the end of a song", false, |test| test.app.advance(true)),
            ("pause", false, |test| test.app.toggle_play()),
            ("resume", true, |test| {
                test.app.playing = false;
                test.app.toggle_play();
            }),
            ("a finished song again", true, |test| {
                (test.app.playing, test.app.finished) = (false, true);
                test.app.toggle_play();
            }),
            ("back to the start", false, |test| test.app.previous()),
            ("previous on a finished first song", true, |test| {
                at_first_song(test);
                (test.app.playing, test.app.finished) = (false, true);
                test.app.previous();
            }),
            ("previous on a first song that loads", true, |test| {
                at_first_song(test);
                test.app.loading = Some(1);
                test.app.previous();
            }),
            ("previous on a first song that plays", false, |test| {
                at_first_song(test);
                test.app.previous();
            }),
        ];
        for (what, is_other, step) in steps {
            for entry in ["Play", "Shuffle"] {
                let mut test = signed_in();
                choose(&mut test, "Evening", entry);
                choose(&mut test, "Morning", "Add to queue");
                choose(&mut test, "Morning", "Download");
                step(&mut test);
                answer(&mut test, "Morning", 41..=42);
                assert!(queued(&test).ends_with(&[41, 42]) && downloaded(&test).len() == 1, "{what}, {entry}");
                answer(&mut test, "Evening", 11..=30);
                assert_eq!(test.app.playing_from.as_deref() != Some("Evening"), is_other, "{what}, {entry}");
            }
        }

        for is_playing in [true, false] {
            for entry in ["Play", "Shuffle"] {
                let mut test = signed_in();
                (test.app.playing, test.app.playing_from) = (is_playing, Some("Morning".into()));
                choose(&mut test, "Evening", entry);
                choose(&mut test, "Evening", "Download");
                choose(&mut test, "Morning", if is_playing { "Pause" } else { "Play" });
                answer(&mut test, "Evening", 11..=30);
                let from = if is_playing { "Evening" } else { "Morning" };
                assert_eq!((test.app.playing_from.as_deref(), downloaded(&test).len()), (Some(from), 1), "{entry}, {is_playing}");
            }
        }

        let mut test = signed_in();
        (test.app.queue, test.app.queue_index, test.app.current) = (Vec::new(), 0, None);
        choose(&mut test, "Evening", "Play");
        choose(&mut test, "Morning", "Add to queue");
        answer(&mut test, "Morning", 41..=42);
        assert_eq!(queued(&test), [41, 42]);
        answer(&mut test, "Evening", 11..=12);
        assert_eq!(queued(&test), [11, 12], "a list that starts by itself is not chosen by hand");
    }

    #[test]
    fn a_request_that_is_not_taken_has_failed() {
        let mut test = signed_in();
        let fill = |test: &TestApp| while test.app.net.send(Cmd::LoadHome) {};
        fill(&test);
        choose(&mut test, "Evening", "Download");
        assert!(toast(&test).starts_with("Could not load “Evening”: "), "{}", toast(&test));
        asked(&mut test);
        answer(&mut test, "Evening", 11..=12);
        assert!(downloaded(&test).is_empty());

        fill(&test);
        let evening = test.app.playlists[1].clone();
        test.app.open_playlist_from(&evening);
        assert!(!test.app.open_playlist.as_ref().unwrap().loading);
        test.app.open_playlist.as_mut().unwrap().loading = true;
        let open = test.app.open_playlist.clone().unwrap();
        test.app.restore_loc(crate::app::Loc::Playlist(open));
        assert!(!test.app.open_playlist.as_ref().unwrap().loading, "on the way back");
    }

    #[test]
    fn a_hostile_name_can_be_pointed_at() {
        let names = [
            "All the songs that I wanted to hear again before the end of the year ".repeat(40),
            "W".repeat(5000),
            "夜に聴きたい静かな曲と雨の日の音楽".into(),
            "夜".repeat(3000),
            "One\nTwo\r\nThree\n\n\nFour".into(),
            "\n\n\n".into(),
            "أغاني المساء مع الأصدقاء".into(),
            "\u{202e}\u{200b}\u{301}\u{301}\u{301}".into(),
        ];
        for (theme, start) in [("Flood", flood as fn(Vec2) -> TestApp), ("Board", board)] {
            for title in ["Song 2", "東京の夜", "Ночь"] {
                for (n, name) in names.iter().enumerate() {
                    let case = format!("{theme}, {title}, name {n}");
                    let mut test = start(WINDOW);
                    test.app.playlists = vec![Playlist { uuid: "own".into(), title: name.clone(), number_of_tracks: Some(3), ..Default::default() }];
                    test.app.current = Some(crate::model::Track { title: title.into(), ..song(2) });
                    let mut test = opened(test);
                    let wall = place(&test, "wall");
                    let liked = cover_of(&mut test, "Liked Songs");
                    test.frame(vec![Event::PointerMoved(liked.center() + vec2(liked.width() + super::GAP, 0.0))]);
                    let mut drawn = settled(&mut test);
                    let pointed = test.app.pointed.as_ref().map(|pointed| pointed.title.as_str());
                    assert_eq!(pointed, Some(name.as_str()), "{case}");
                    assert_eq!(place(&test, "wall"), wall, "{case}");
                    assert_eq!(texts_in(&test, &drawn, "artist"), ["3 songs"], "{case}");
                    let full = test.ctx.fonts(|fonts| fonts.font_atlas_fill_ratio());
                    assert!(full < 1.0, "the font texture is full: {case}");
                    test.frame(vec![Event::PointerGone]);
                    drawn = settled(&mut test);
                    assert_eq!(texts_in(&test, &drawn, "title"), [title], "{case}");
                }
            }
        }
    }

    #[test]
    fn in_a_jam_the_menu_asks_the_room() {
        for (entry, answer) in [("Shuffle", ""), ("Add to queue", "Added to queue")] {
            let mut test = opened(flood(WINDOW));
            keep(&mut test, "Evening", 11..=30);
            test.app.join_silent_jam();
            test.app.toast = None;
            let before = (queued(&test), test.app.cfg.shuffle, test.app.playing_from.clone());
            choose(&mut test, "Evening", entry);
            assert_eq!((queued(&test), test.app.cfg.shuffle, test.app.playing_from.clone()), before, "{entry}: only the room changes the queue");
            assert_eq!(toast(&test), answer);
        }
    }

    #[test]
    fn shuffle_starts_a_playlist_anew_that_plays_already() {
        let mut test = opened(flood(WINDOW));
        keep(&mut test, "Evening", 11..=30);
        test.app.playing_from = Some("Evening".into());
        test.app.cfg.shuffle = true;
        choose(&mut test, "Evening", "Shuffle");
        assert!(test.app.cfg.shuffle && queued(&test).len() == 20);
    }

    #[test]
    fn the_menu_offers_what_makes_sense() {
        let entries = |test: &mut TestApp, name: &str| {
            let at = cover_of(test, name).center();
            test.press(at, PointerButton::Secondary);
            let drawn = settled(test);
            test.frame(vec![escape()]);
            ["Play", "Shuffle", "Add to queue", "Open", "Turn Mix on", "Turn Mix off", "Download", "Remove download", "Edit details", "Delete"].into_iter().filter(|entry| drawn.contains(&format!("  {entry}"))).collect::<Vec<_>>()
        };
        let mut test = opened(flood(WINDOW));
        assert_eq!(entries(&mut test, "Evening"), ["Play", "Shuffle", "Add to queue", "Open", "Turn Mix on", "Edit details", "Delete"]);
        choose(&mut test, "Evening", "Turn Mix on");
        assert_eq!(test.app.cfg.mix_lists, ["Evening"]);
        assert_eq!(entries(&mut test, "Evening"), ["Play", "Shuffle", "Add to queue", "Open", "Turn Mix off", "Edit details", "Delete"]);
        choose(&mut test, "Evening", "Turn Mix off");
        assert!(test.app.cfg.mix_lists.is_empty());
        let list = |uuid: &str| Playlist { uuid: uuid.into(), ..Default::default() };
        assert!(["album:1", "artist:7"].iter().all(|uuid| test.app.card_state(&list(uuid)).mix.is_none()), "no playlists");
        test.app.cfg.set_transition(crate::transition::TransitionMode::Mix);
        test.app.downloads.sign_in(1);
        assert_eq!(entries(&mut test, "Liked Songs"), ["Play", "Shuffle", "Add to queue", "Open", "Download"], "everything is mixed anyway");
        test.app.downloads.keep(Collection { kind: "liked".into(), id: LIKED_UUID.into(), title: "Liked Songs".into(), cover: None, tracks: vec![song(5)] });
        assert_eq!(entries(&mut test, "Liked Songs"), ["Play", "Shuffle", "Add to queue", "Open", "Remove download"]);
        assert!(test.app.card_state(&list("artist:7")).download.is_none(), "an artist cannot be downloaded");
    }

    #[test]
    fn a_kept_list_that_is_read_from_disk_is_loaded_anew() {
        let mut test = opened(flood(WINDOW));
        keep(&mut test, "Evening", 11..=30);
        asked(&mut test);
        let playlist = test.app.playlists[1].clone();
        test.app.apply_pl_action(playlist, PlAction::Download(true));
        assert!(asked(&mut test).iter().any(|cmd| matches!(cmd, Cmd::LoadPlaylist { uuid } if uuid == "Evening")));
    }
}
