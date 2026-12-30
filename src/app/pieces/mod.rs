//! Draws a view of a theme: the grid says where, and one function per element says what.

mod detail;
mod drawer;
mod flooded;
mod font_texture;
mod header;
mod large_text;
mod library;
mod more;
#[cfg(test)]
mod odd_designs;
#[cfg(test)]
pub use odd_designs::accepted as accepted_designs;
mod opening;
#[cfg(test)]
mod own_colors;
mod page_room;
mod player;
mod queue;
mod queue_level;
mod queue_menu;
mod relief;
mod ribbon;
mod seek_line;
mod shrink;
mod stage;
mod text_nav;
pub mod timeline;
mod wall;
mod waveforms;
mod words;

use std::borrow::Cow;
use std::collections::BTreeSet;

use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontFamily, FontId, Id, Layout, Pos2, Rangef, Rect, RichText, Sense, Ui, UiBuilder,
    Vec2, WidgetText,
};

use super::elsewhere::By;
use super::{track_menu, App, TrackAction, TrackCtx, View as Page};
use crate::flood::{Shore, Side};
use crate::model::{Album, Artist, Track};
use crate::theme::layout::{arrange, inside, Align, Cell, Drawing, Placed, What};
use crate::theme::{edge_on, element_look, file_look, fill_on, look, mirror, popup_look, window_ground, with_look, Ground, Mirror};
use crate::theme::parts::{Click, ControlsStyle, Drag, Element, Font, GroupStyle, LyricsStyle, NavStyle, Options, Piece, Rows, SeekStyle, Style, TextSize};
use crate::theme::read::{cell_has, has, View};
use crate::ui;

pub use drawer::Drawer;
pub use flooded::Flooded;
pub use font_texture::{empty as empty_texture, used_rows, FULL, TEXTURE_LIMIT};
pub use header::HEADER_HEIGHT;
pub use large_text::LargeText;
pub use more::{menu_scroll, shows_context_menu};
pub use player::{repeat_tip, SeekDrag};
pub use queue::{close_button, drag_handle, scroll_at_edges, title_before, Held, RowDrag, Rows as RowPlaces, CLOSE, FADED};
pub use queue_menu::QueueMenu;
pub use relief::has_stage;
#[cfg(test)]
pub use relief::tests::covers_of_a_glide;
#[cfg(test)]
pub use seek_line::Line as SeekLine;
pub use seek_line::LateLine;
pub use shrink::{Shrink, SECONDS as SHRINK_SECONDS};
pub use stage::Stage;
#[cfg(test)]
pub use timeline::tests::started;
#[cfg(test)]
pub use waveforms::tests as waveform_tests;
pub use wall::{Pointed, Wall};
pub(super) use wall::WallKind;
pub use words::{word_lyrics_switch, Reader};
use player::Grab;
use wall::Covered;
use library::{LIBRARY_COLLAPSED, LIBRARY_EXPANDED};
use more::{Extras, Missing};

/// Without its padding.
const QUEUE_WIDTH: f32 = 310.0;
/// How far the scroll bar of the page lies out in the padding, if there is that much.
const SCROLL_BAR_REACH: f32 = 18.0;
/// How far what an element paints can reach out of its cell.
const SPILL: f32 = 4.0;

#[derive(Default)]
pub struct PieceRects {
    /// What can be seen of the first settings button.
    pub settings: Option<Rect>,
    /// It is the word in a text nav, with other words above and below it.
    pub settings_is_a_word: bool,
    /// The grounds that have a colour of the file although its recipe is "glass".
    pub own_grounds: Vec<Rect>,
    /// The settings button that was clicked last.
    pub profile_menu_button: Option<Rect>,
    /// The outermost group with the play button in it.
    pub controls: Option<Rect>,
    /// A cover has the effects.
    pub effects: bool,
    pub missing: Missing,
    /// The view has a search field of its own, with enough room.
    has_search: bool,
    extras: Extras,
    /// So the button for it can be left out where that spares the other ones a "…" menu.
    area_opens_detail: bool,
    /// A "…" menu is open.
    pub menu_open: bool,
    /// The page and the play button, inside their padding.
    #[cfg(test)]
    pub needed: [Option<Rect>; 2],
    /// Everything in the view, by its name.
    #[cfg(test)]
    pub places: Vec<(String, Rect)>,
    /// Where it would be if nothing made room.
    #[cfg(test)]
    pub unscaled: Vec<(String, Rect)>,
}

pub enum Want {
    Play,
    Previous,
    Next,
    Shuffle,
    Repeat,
    Volume(f32),
    Mute,
    Like(u64, bool),
    Queue,
    Detail,
    Jam,
    Open(Drawer),
    Wall(WallKind),
    Settings,
    Track(Box<(Track, TrackAction)>),
    Artist(Artist),
    Album(Album),
    /// Loads the current song of the queue, and plays it if this is true.
    Load(bool, By),
    /// Plays a song of the queue from this second. The index alone can be another song by now.
    From { index: usize, id: u64, at: f64 },
    Jump { index: usize, id: u64 },
    Remove { index: usize, id: u64 },
    ClearQueue,
    ToPlaying,
    LeaveJam,
}

/// What the cells of a drawing need to know of the view around them.
#[derive(Clone, Copy)]
struct Around<'a> {
    placed: &'a [Placed<'a>],
    /// The cells below an open wall.
    hidden: &'a [&'a str],
    /// The cells below a wall that flows in, and its area. What they paint beyond it would lie beside the wall.
    below: Option<(&'a [&'a str], Rect)>,
    /// The cells with the song's menu.
    menus: &'a [&'a str],
    /// What a click does that nothing takes, and whether the pointer is where it would.
    click: Option<Click>,
    hovered: bool,
    /// The same for a drag.
    drag: Option<Drag>,
    /// Inside the edges of the innermost group with a background.
    card: Rect,
    ground: Ground,
    /// Where the large cover is mirrored on that card.
    mirror: Option<(Rect, Mirror)>,
}

impl Around<'_> {
    /// What lies under a cell in `rect`.
    fn ground_at(&self, rect: Rect) -> Ground {
        self.mirror.filter(|(area, _)| area.intersects(rect)).map_or(self.ground, |(_, mirror)| mirror.ground)
    }

    /// Inside a cell in `rect`, and what its background is painted with.
    fn on(self, style: &Style, rect: Rect) -> (Self, Option<Color32>) {
        let Some(background) = style.background else { return (self, None) };
        let (fill, ground) = fill_on(background, self.ground_at(rect));
        (Self { ground, mirror: None, ..self }, Some(fill))
    }
}

impl App {
    /// Draws a whole view and carries out what was clicked.
    pub(super) fn draw_view(&mut self, ui: &mut Ui, view: &View) {
        let area = ui.max_rect();
        let window = ui.ctx().screen_rect().size();
        let at_rest = view.drawing(area.width());
        let share = self.step_shrink(ui.ctx(), at_rest, window);
        let scrolled = (share > 0.0).then(|| at_rest.scrolled(share, window));
        let drawing = scrolled.as_ref().unwrap_or(at_rest);
        let is_detail = self.draws_detail();
        ui.set_opacity(self.stage.opening.opacity());
        self.forget_scrub_of_another_song();
        self.song_links = std::mem::take(&mut self.song_links_now);
        self.seek_area = None;
        #[cfg(test)]
        {
            self.seek_line = None;
        }
        if has(drawing, &|piece| piece.options == Options::Lyrics(LyricsStyle::Line)) {
            self.time_lyrics(ui.ctx());
        }
        self.settle_fonts(ui.ctx(), drawing);
        self.measure_ribbon(ui, drawing);
        self.forget_pointed_without_wall();
        let (mut texts, fitted) = (self.texts_with_a_size(drawing), has(drawing, &is_fit));
        let pointed = self.pointed.take();
        if pointed.is_some() {
            // The song is measured too.
            texts.extend(self.texts_with_a_size(drawing));
        }
        if self.large_text.limit(ui.ctx(), texts, fitted) {
            self.start_texture_anew(ui.ctx(), drawing);
        }
        self.sidebar_t = ui.ctx().animate_bool_with_time_and_easing(
            Id::new("library_open"),
            self.cfg.sidebar_expanded,
            0.24,
            egui::emath::easing::cubic_in_out,
        );
        let mut placed = self.arrange_with_menu(ui, drawing);
        #[cfg(test)]
        {
            self.rects.unscaled = page_room::places(&placed);
        }
        let made = self.with_room_for_page(ui, drawing, &placed, true);
        let drawing = made.as_ref().unwrap_or(drawing);
        if made.is_some() {
            placed = self.arrange_with_menu(ui, drawing);
        }
        if share > 0.0 && share < 1.0 {
            self.find_rooms_at_rest(ui, at_rest);
        }
        self.pointed = pointed;
        let placed = self.arrange_pointed(ui, drawing, placed);
        self.step_stage(ui, drawing, &placed);
        #[cfg(test)]
        {
            self.rects.needed = page_room::found(&placed, ui.ctx().screen_rect().size());
            self.rects.places = page_room::places(&placed);
        }
        self.find_search(ui.ctx(), &placed);
        // Below the detail view the flood of the main view goes on, for the edges and for when it closes.
        let tide = self.step_flood(ui.ctx(), if is_detail { self.design.main.background } else { view.background });
        let edges = self.place_opening(ui.ctx(), tide.as_ref());
        if is_detail {
            self.flooded.moves = None;
        }
        let tide = tide.filter(|_| !is_detail);
        self.front = tide.as_ref().map(|tide| tide.front);
        self.flooded.edge = tide.as_ref().map(|tide| tide.edge);
        if self.fit_texts(ui.ctx(), &placed) {
            self.start_texture_anew(ui.ctx(), drawing);
        }
        let player = drawing.cells.iter().find(|cell| cell_has(cell, &Piece::has_play));
        self.rects.controls = player.and_then(|cell| place_of(&placed, cell));
        let ground = window_ground(view.background);
        self.rects.own_grounds.extend(ground.breaks_glass.then(|| ui.ctx().screen_rect()));
        let mirror = self.mirror_on(ui, drawing, &placed, ground);
        self.draws_view = true;
        let flows = self.wall_flows(tide.is_some());
        let wall = self.step_wall(ui.ctx(), flows).then(|| Covered::find(area, window, drawing, &placed)).flatten();
        if let Some(wall) = wall.as_ref().filter(|_| self.wall.t < 1.0) {
            self.take_keyboard_from(ui, wall.area, !self.wall.is_open);
        }
        self.take_covered_keyboard(ui);
        let hidden = wall.as_ref().filter(|_| self.wall.t == 1.0).map_or(&[][..], |wall| &wall.names);
        let nav = placed.iter().find(|placed| matches!(&placed.cell.what, What::Piece(piece) if piece.element == Element::Nav));
        let moving = wall.as_ref().filter(|_| flows && self.wall.t < 1.0).zip(tide.as_ref());
        let mut shore = moving.map(|(wall, tide)| {
            let is_mirrored = nav.is_some_and(|nav| nav.rect.left() >= wall.area.right() - 1.0);
            Shore::new(wall.area, self.wall.t, is_mirrored, tide)
        });
        let below = moving.map(|(wall, _)| (&wall.names[..], wall.area));
        self.wall.has_pointer = shore.as_ref().map_or(self.wall.is_open, |shore| {
            // egui matches a tap with the frame before it, which had no pointer. There the wall has to block the page.
            ui.ctx().pointer_latest_pos().is_none_or(|pointer| shore.is_on_wall(pointer, ui.ctx().screen_rect()))
        });
        let is_covered = ui.ctx().pointer_latest_pos().is_some_and(|pointer| self.stage.opening.covers(pointer));
        self.wall.has_pointer &= !is_covered;
        ui::set_covered(ui.ctx(), is_covered);
        // The page is drawn first, and the first scroll area under the pointer takes the wheel.
        let is_over_wall = |wall: &Covered| self.wall.has_pointer && ui.rect_contains_pointer(wall.area);
        let takes_wheel = is_covered || wall.as_ref().is_some_and(is_over_wall);
        let mut wheel = takes_wheel.then(|| ui.ctx().input_mut(|input| std::mem::take(&mut input.smooth_scroll_delta)));
        let menus: Vec<&str> = titles(drawing).into_iter().map(|(title, group)| group.unwrap_or(title)).collect();
        self.draw_cells(ui, drawing, Around { placed: &placed, hidden, below, menus: &menus, click: None, hovered: false, drag: None, card: ui.clip_rect(), ground, mirror });
        self.finish_seek_lines(ui);
        if let Some(wheel) = wheel.take_if(|_| !is_covered) {
            ui.ctx().input_mut(|input| input.smooth_scroll_delta = wheel);
        }
        let mut of_page = self.take_holes();
        let corners = self.corner_places(ui, &placed);
        if let Some(wall) = &wall {
            let taken: Vec<Rect> = corners.iter().map(|(tile, _)| *tile).collect();
            if shore.is_some() {
                self.flooded.painter.keep(ui.painter(), wall.area);
            }
            self.draw_wall(ui, wall, ground, &taken, shore.is_some());
            if let Some(shore) = &mut shore {
                shore.tiles = taken;
                self.flooded.painter.curtain(ui.painter(), shore.clone());
            }
        }
        let of_wall = self.take_holes();
        self.corner_tiles(ui, &corners);
        self.draws_view = false;
        if let Some(tide) = &tide {
            let floods = if let Some(shore) = shore {
                vec![(Side::LeftOf(shore.clone()), of_wall), (Side::RightOf(shore), of_page)]
            } else {
                of_page.extend(of_wall);
                vec![(Side::Everywhere, of_page)]
            };
            self.paint_flood(ui.ctx(), tide, floods);
        }
        self.paint_opening(ui, edges);
        if let Some(wheel) = wheel {
            // for what lies above the view
            ui.ctx().input_mut(|input| input.smooth_scroll_delta = wheel);
        }
        if !is_detail {
            self.prepare_relief(ui);
        }
        self.carry_out_wants();
        if !ui.input(|i| i.pointer.any_down()) {
            // The seek bar may be gone before the mouse button is let go.
            self.scrubbing = false;
            self.seek_drag = None;
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.end_drag();
        }
    }

    fn arranged<'d>(&self, ui: &Ui, drawing: &'d Drawing) -> Vec<Placed<'d>> {
        let area = ui.max_rect();
        arrange(drawing, area, area.size(), &mut |cell, room| self.measure_shown(ui, cell, room))
    }

    fn measure_shown(&self, ui: &Ui, cell: &Cell, room: Vec2) -> Vec2 {
        match &cell.what {
            // The size of the frame before would only cost room in the font texture.
            What::Piece(piece) if is_fit(piece) => self.measure(ui, &cell.name, piece, room),
            What::Piece(piece) => self.measure(ui, &cell.name, &self.sized(&cell.name, piece), room),
            What::Group(..) => Vec2::ZERO,
        }
    }

    /// Whether the font texture was emptied for them.
    fn fit_texts(&mut self, ctx: &egui::Context, placed: &[Placed]) -> bool {
        let window = ctx.screen_rect().size();
        let mut names = BTreeSet::new();
        let mut texts = Vec::new();
        for Placed { cell, rect } in placed {
            let What::Piece(piece) = &cell.what else { continue };
            if is_fit(piece) {
                let room = inside(*rect, &piece.style.padding, window).size();
                let room = self.shrink.at_rest.get(&cell.name).copied().unwrap_or(room);
                self.large_text.fit(ctx, &cell.name, self.widest_texts(piece), family(piece.font()), room);
                texts.extend(self.texts(piece, self.large_text.fitted_size(&cell.name)));
                names.insert(cell.name.as_str());
            }
        }
        self.large_text.keep(&names);
        self.large_text.limit_fitted(ctx, texts)
    }

    /// `piece` with the size that its text is drawn in.
    fn sized<'p>(&self, name: &str, piece: &'p Piece) -> Cow<'p, Piece> {
        let size = if is_fit(piece) {
            TextSize::Fitted(self.large_text.limited_fitted_size(name))
        } else {
            let wanted = points(piece);
            let size = self.large_text.limited(wanted);
            if size == wanted {
                return Cow::Borrowed(piece);
            }
            TextSize::Points(size)
        };
        let mut piece = piece.clone();
        piece.style.size = Some(size);
        Cow::Owned(piece)
    }

    fn texts_with_a_size(&self, drawing: &Drawing) -> Vec<large_text::Text> {
        let texts = |cell: &Cell| match &cell.what {
            What::Group(inner, _) => self.texts_with_a_size(inner),
            What::Piece(piece) if is_fit(piece) => Vec::new(),
            What::Piece(piece) => self.texts(piece, points(piece)),
        };
        drawing.cells.iter().flat_map(texts).collect()
    }

    /// Everything that `piece` shows during the song.
    fn texts(&self, piece: &Piece, size: f32) -> Vec<large_text::Text> {
        let text = |parts, windows| large_text::Text { family: family(piece.font()), size, parts, windows };
        let widest = self.widest_texts(piece);
        match piece.element {
            // The commas come last in the parts, and between the names on the screen.
            Element::Artist => widest.into_iter().map(|parts| text(parts, 1.0)).chain([text(vec![", ".into()], f32::INFINITY)]).collect(),
            Element::Time | Element::Lyrics => widest.into_iter().map(|parts| text(parts, f32::INFINITY)).collect(),
            Element::Timeline => self.stage.ribbon.text().into_iter().collect(),
            _ => widest.into_iter().map(|parts| text(parts, 1.0)).collect(),
        }
    }

    fn start_texture_anew(&self, ctx: &egui::Context, drawing: &Drawing) {
        self.settle_fonts(ctx, drawing);
        self.large_text.draw_letters(ctx);
    }

    /// The texts of an element that its size must be right for, each as parts side by side.
    fn widest_texts(&self, piece: &Piece) -> Vec<large_text::Parts> {
        match (piece.element, &piece.options) {
            (Element::Title, _) => vec![vec![self.title()]],
            (Element::Artist, _) => vec![self.artist_parts()],
            // The digits change every second, and in some fonts they differ in width.
            (Element::Time, _) => {
                let time = self.time().unwrap_or_default();
                let digits = ('0'..='9').map(|digit| time.chars().map(|c| if c.is_ascii_digit() { digit } else { c }).collect());
                digits.map(|time| vec![time]).collect()
            }
            (Element::Status, Options::Status(show)) => vec![vec![self.status(show).map_or_else(String::new, |(_, text)| text)]],
            // With the letters of one line, all large text would change its size from line to line.
            (Element::Lyrics, Options::Lyrics(LyricsStyle::Line)) => vec![vec![self.lyrics_view.letters.clone()]],
            _ => Vec::new(),
        }
    }

    /// In each of its font files, egui gives all sizes that round to the same pixels the line height of
    /// the first one it meets. Which sizes those are depends on the interface size. With the header, the
    /// player and the top of the detail view first, in this order, everything is as high wherever a
    /// theme puts them.
    fn settle_fonts(&self, ctx: &egui::Context, drawing: &Drawing) {
        let full = self.draws_detail();
        let has_status = has(drawing, &|piece| matches!(&piece.options, Options::Status(show) if self.status(show).is_some()));
        let fonts = [
            Some(FontId::proportional(header::SEARCH_ICON)),
            Some(FontId::proportional(header::TOP_ICON)),
            Some(FontId::new(player::TITLE, ui::strong_family())),
            self.current.as_ref().map(|_| FontId::proportional(player::ARTIST)),
            has_status.then(|| FontId::proportional(player::STATUS)),
            Some(FontId::new(ui::BUTTON_ICON, ui::bold_family())),
            Some(FontId::new(ui::BUTTON_ICON, ui::fill_family())),
            Some(FontId::new(ui::PLAY_ICON, ui::fill_family())),
            Some(FontId::proportional(player::TIME)),
            Some(FontId::proportional(player::SPEAKER)),
            Some(ui::heart_font(player::HEART, self.plays_liked())),
            full.then(|| FontId::proportional(ui::SEGMENT)),
            full.then(|| FontId::new(detail::TITLE, ui::display_family())),
            full.then(|| FontId::proportional(detail::ARTIST)),
        ];
        ctx.fonts(|all| {
            for font in fonts.iter().flatten() {
                all.row_height(font);
            }
        });
    }

    fn draw_cells(&mut self, ui: &mut Ui, drawing: &Drawing, around: Around) {
        let window = ui.ctx().screen_rect().size();
        let downwards = Layout::top_down(egui::Align::Min);
        // The relief reaches over the rest of its view, so it is drawn first and lies below.
        let has_relief = |cell: &&Cell| cell_has(cell, &|piece| piece.element == Element::Relief);
        // A seek line takes clicks across the whole window, so what stands beside it comes later and wins. Without
        // anything there the order stays, because Tab follows it.
        let has_line = |cell: &&Cell| !has_relief(cell) && seek_line::crosses_a_neighbour(cell, &drawing.cells, around.placed);
        let others = drawing.cells.iter().filter(|cell| !has_relief(cell) && !has_line(cell));
        for cell in drawing.cells.iter().filter(has_relief).chain(drawing.cells.iter().filter(has_line)).chain(others) {
            let Some(rect) = place_of(around.placed, cell) else { continue };
            match &cell.what {
                What::Group(inner, GroupStyle(style)) => {
                    let is_hidden = around.hidden.contains(&cell.name.as_str());
                    let around = if is_hidden { around } else { self.click_area(ui, &cell.name, style, rect, around) };
                    let (mut around, fill) = around.on(style, rect);
                    let mut child = section(ui, &cell.name, style, fill, around.ground, rect, inside(rect, &style.padding, window), downwards);
                    if fill.is_some() {
                        self.rects.own_grounds.extend(around.ground.breaks_glass.then_some(rect));
                        around.card = child.clip_rect();
                        around.mirror = self.mirror_on(ui, inner, around.placed, around.ground);
                    }
                    self.draw_cells(&mut child, inner, around);
                }
                What::Piece(piece) if around.hidden.contains(&cell.name.as_str()) => self.load_for_hidden(ui, &cell.name, piece, rect),
                What::Piece(piece) => {
                    // also while nobody sings and it takes no room
                    if piece.options == Options::Lyrics(LyricsStyle::Line) {
                        self.need_lyrics();
                    }
                    let piece = &*self.sized(&cell.name, piece);
                    let smaller = self.smaller(ui, &cell.name, piece, rect.size());
                    let size = smaller.as_ref().map_or_else(|| self.drawn_size(ui, &cell.name, piece, rect.size()), |smaller| smaller.size);
                    if size == Vec2::ZERO {
                        continue;
                    }
                    let (around, fill) = self.click_area(ui, &cell.name, &piece.style, rect, around).on(&piece.style, rect);
                    if fill.is_some() {
                        self.rects.own_grounds.extend(around.ground.breaks_glass.then_some(rect));
                    }
                    let mut content = content_rect(rect, size, piece, window);
                    if let Some(front) = self.front.filter(|_| piece.options == Options::Time { follows_flood: true }) {
                        let room = inside(rect, &piece.style.padding, window);
                        let width = (size.x - (rect.width() - room.width())).min(room.width());
                        // No `clamp`: rounding can put the right end of a full room before the left one.
                        let left = (front - width / 2.0).min(room.right() - width).max(room.left());
                        content = Rect::from_x_y_ranges(left..=left + width, content.y_range());
                    }
                    let layout = match piece.element {
                        // Added up from the left, their places are a hair off. At 125 % that moves the speaker by a pixel.
                        Element::Controls if piece.style.align == Align::End => Layout::right_to_left(egui::Align::Center),
                        Element::Controls | Element::Seek => Layout::left_to_right(egui::Align::Center),
                        _ => downwards,
                    };
                    let place = smaller.as_ref().map(|smaller| smaller.place(content));
                    let laid_out = place.map_or(content, |(_, laid_out, _)| laid_out);
                    let mut child = section(ui, &cell.name, &piece.style, fill, around.ground, rect, laid_out, layout);
                    if piece.element == Element::Settings {
                        // The rings around it when the Rewind is there reach beyond it.
                        child.set_clip_rect(ui.clip_rect());
                    }
                    if matches!(piece.options, Options::Controls { style: ControlsStyle::Plain, .. }) {
                        // The first and the last button reach out of the cell, but take no clicks from what is beside it.
                        let reach = ui.clip_rect().expand2(vec2(player::overhang(ControlsStyle::Plain), 0.0));
                        child.set_clip_rect(Rect::from_x_y_ranges(free_beside(rect, around.placed), child.clip_rect().y_range()).intersect(reach));
                    }
                    if piece.element == Element::Timeline {
                        // Its playhead, and the time beside it, reach a little higher, and the songs to the window's edge.
                        let reach = self.stage.scene.as_ref().map_or(rect, |scene| rect.union(scene.area));
                        child.set_clip_rect(reach.expand2(vec2(0.0, timeline::REACH)).intersect(around.card));
                    }
                    if reaches_beyond_itself(piece) {
                        // So do its shadow and reflection, up to the edges of the card it lies on.
                        child.set_clip_rect(around.card);
                    }
                    if let Some((_, area)) = around.below.filter(|(names, _)| names.contains(&cell.name.as_str())) {
                        child.set_clip_rect(child.clip_rect().intersect(area));
                    }
                    if matches!(piece.options, Options::Cover { effects: true, .. }) {
                        self.cover3d.mirrored = mirror(around.ground, self.cover_ends).strength;
                    }
                    let opens = around.click == Some(Click::Detail) && around.hovered;
                    let has_seek_line = seek_line::has_line(around.placed);
                    if matches!(piece.element, Element::Title | Element::Artist | Element::Status) {
                        self.song_links_now.push(rect);
                    }
                    with_look(element_look(piece.style.color, around.ground_at(rect)), || {
                        ui::use_look(&mut child);
                        if let Some((smaller, (room, _, transform))) = smaller.as_ref().zip(place) {
                            shrink::transformed(&mut child, transform, |ui| self.draw_piece(ui, &cell.name, &smaller.piece, room, opens, has_seek_line));
                        } else {
                            self.draw_piece(&mut child, &cell.name, piece, rect, opens, has_seek_line);
                        }
                    });
                }
            }
        }
    }

    /// So that everything is there when the wall over this piece goes away. `cell` is the whole area.
    fn load_for_hidden(&mut self, ui: &Ui, name: &str, piece: &Piece, cell: Rect) {
        match (&piece.element, &piece.options) {
            (Element::Lyrics, _) => self.load_track_info(),
            (Element::Cover, _) => {
                let size = self.drawn_size(ui, name, piece, cell.size());
                if size != Vec2::ZERO {
                    self.load_cover(content_rect(cell, size, piece, ui.ctx().screen_rect().size()));
                }
            }
            _ => {}
        }
    }

    /// Where the large cover is mirrored on the card with this drawing, if it lies there.
    fn mirror_on(&self, ui: &Ui, drawing: &Drawing, placed: &[Placed], ground: Ground) -> Option<(Rect, Mirror)> {
        if !self.cfg.cover_reflection || self.current.is_none() || (file_look().duo.is_none() && !ground.breaks_glass) {
            return None;
        }
        let (cell, piece) = mirrored_cover(drawing)?;
        let rect = place_of(placed, cell)?;
        let cover = content_rect(rect, self.measure(ui, &cell.name, piece, rect.size()), piece, ui.ctx().screen_rect().size());
        Some((crate::cover3d::floor_below(cover), mirror(ground, self.cover_ends)))
    }

    /// `cell` is the whole area, with the padding. `opens`: the pointer is where a click opens the detail view.
    fn draw_piece(&mut self, ui: &mut Ui, name: &str, piece: &Piece, cell: Rect, opens: bool, has_seek_line: bool) {
        match (&piece.element, &piece.options) {
            (Element::Content, Options::Content(rows)) => {
                self.name_size = piece.style.size.map(|_| points(piece));
                self.piece_content(ui, cell, *rows);
            }
            (Element::Nav, Options::Nav { style: NavStyle::Text, show }) => self.piece_text_nav(ui, show),
            (Element::Nav, _) => self.piece_nav(ui),
            (Element::Home, _) => self.piece_home(ui),
            (Element::Search, _) => self.piece_search(ui),
            (Element::Settings, _) => self.piece_settings(ui),
            (Element::Cover, Options::Cover { effects, .. }) => self.piece_cover(ui, piece, *effects, opens),
            (Element::Relief, _) => self.piece_relief(ui, piece, cell),
            (Element::Timeline, _) => self.piece_timeline(ui),
            (Element::Levels, _) => self.piece_levels(ui),
            (Element::Title, _) => self.piece_title(ui, piece, has_seek_line),
            (Element::Artist, _) => self.piece_artist(ui, piece),
            (Element::Time, _) => {
                let room = inside(cell, &piece.style.padding, ui.ctx().screen_rect().size());
                self.piece_time(ui, piece, room.width());
            }
            (Element::Status, Options::Status(show)) => self.piece_status(ui, piece, show),
            (Element::Controls, Options::Controls { buttons, style }) => self.piece_controls(ui, name, buttons, *style),
            (Element::Seek, Options::Seek { style: SeekStyle::Line }) => self.piece_seek_line(ui, name, cell),
            (Element::Seek, _) => self.piece_seek(ui),
            (Element::Queue, _) => self.piece_queue(ui),
            (Element::Lyrics, Options::Lyrics(LyricsStyle::Column)) => self.piece_lyrics(ui),
            (Element::Lyrics, Options::Lyrics(LyricsStyle::Line)) => {
                let room = inside(cell, &piece.style.padding, ui.ctx().screen_rect().size()).size();
                self.piece_sung_line(ui, piece, room);
            }
            (Element::Tabs, Options::Tabs(style)) => self.piece_tabs(ui, *style),
            (Element::Close, _) => self.piece_close(ui),
            (Element::Content | Element::Cover | Element::Status | Element::Controls | Element::Lyrics | Element::Tabs, _) => {}
        }
    }

    /// What an element needs with its padding; zero if there is nothing of it now.
    fn measure(&self, ui: &Ui, name: &str, piece: &Piece, room: Vec2) -> Vec2 {
        let window = ui.ctx().screen_rect().size();
        let inner = inside(Rect::from_min_size(Pos2::ZERO, room), &piece.style.padding, window).size();
        let text = |text: WidgetText| with_a_hair(text_size(ui, text, inner.x), inner.x);
        let as_high_as_the_room = |width: f32| vec2(width + (room.x - inner.x), room.y);
        let size = match (&piece.element, &piece.options) {
            (Element::Nav, Options::Nav { style: NavStyle::Text, .. }) => return as_high_as_the_room(text_nav::WIDTH),
            (Element::Nav, _) => {
                return as_high_as_the_room(LIBRARY_COLLAPSED + (LIBRARY_EXPANDED - LIBRARY_COLLAPSED) * self.sidebar_t);
            }
            (Element::Queue, _) if self.queue_open => return as_high_as_the_room(QUEUE_WIDTH),
            (Element::Content, _) => return room,
            (Element::Home | Element::Settings, _) => Vec2::splat(HEADER_HEIGHT),
            (Element::Search, _) => vec2(inner.x, HEADER_HEIGHT),
            (Element::Cover, Options::Cover { size, .. }) => {
                let side = inner.min_elem();
                Vec2::splat(size.fixed(side, window).map_or(side, |size| size.min(side)))
            }
            (Element::Relief, _) => Vec2::splat(inner.min_elem()),
            (Element::Title, _) => text(self.title_text(ui, piece)),
            (Element::Artist, _) => self.artist_size(ui, piece).min(vec2(inner.x, f32::INFINITY)),
            (Element::Time, _) => self.time_size(ui, piece, inner.x).map_or(Vec2::ZERO, |size| with_a_hair(size, inner.x)),
            (Element::Status, Options::Status(show)) => {
                self.status_text(ui, piece, show).map_or(Vec2::ZERO, |(_, status)| text(status))
            }
            (Element::Controls, Options::Controls { buttons, style }) => self.controls_size(ui, name, buttons, *style, inner.x),
            (Element::Seek, Options::Seek { style: SeekStyle::Line }) => vec2(inner.x, seek_line::ROOM),
            (Element::Seek, _) => vec2(inner.x, 20.0),
            // One endless line would otherwise take the room from everything else.
            (Element::Lyrics, Options::Lyrics(LyricsStyle::Line)) => self.sung_line_size(ui, piece, inner, 2),
            (Element::Lyrics, _) if self.current.is_some() => inner,
            (Element::Timeline, _) if self.current.is_some() => inner,
            (Element::Levels, _) if self.current.is_some() => timeline::levels_size(ui),
            (Element::Tabs, _) if self.current.is_some() => self.tabs_size(ui),
            (Element::Close, _) => Vec2::splat(detail::CLOSE),
            _ => Vec2::ZERO,
        };
        if size == Vec2::ZERO { size } else { size + room - inner }
    }

    /// What it takes up in `room`, with its padding. The time asks for the room of its widest digits, and the
    /// sung line uses more rows than it asks for where it finds them.
    fn drawn_size(&self, ui: &Ui, name: &str, piece: &Piece, room: Vec2) -> Vec2 {
        let asked = self.measure(ui, name, piece, room);
        if asked == Vec2::ZERO {
            return asked;
        }
        let inner = inside(Rect::from_min_size(Pos2::ZERO, room), &piece.style.padding, ui.ctx().screen_rect().size()).size();
        let size = match (&piece.element, &piece.options) {
            (Element::Time, _) => {
                self.time_text(ui, piece, inner.x).map_or(Vec2::ZERO, |text| with_a_hair(text_size(ui, text, f32::INFINITY), inner.x))
            }
            (Element::Lyrics, Options::Lyrics(LyricsStyle::Line)) => self.sung_line_size(ui, piece, inner, usize::MAX),
            _ => return asked,
        };
        size + room - inner
    }

    /// Comes before what lies in the area, so that the buttons and links there win.
    fn click_area<'a>(&mut self, ui: &Ui, name: &str, style: &Style, rect: Rect, around: Around<'a>) -> Around<'a> {
        let menu = around.menus.contains(&name);
        if self.current.is_none() || !(menu || style.click.is_some() || style.drag.is_some()) {
            return around;
        }
        if style.drag == Some(Drag::Seek) {
            self.seek_area = Some(rect);
        }
        let click = style.click.or(around.click);
        let drag = style.drag.or(around.drag);
        // An area takes the drags of the one around it along, or it could not keep them from it.
        let sense = if drag.is_some() { Sense::click_and_drag() } else { Sense::click() };
        let resp = ui.interact(rect, Id::new(("click", name)), sense);
        if drag == Some(Drag::Seek) {
            self.drag_seek(ui, &resp, Grab::Along);
        }
        let hovered = resp.hovered() || (style.click.is_none() && around.hovered);
        let want = match click {
            Some(Click::Detail) => Some(Want::Detail),
            Some(Click::Play) => Some(Want::Play),
            Some(Click::None) | None => None,
        };
        if hovered && want.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            self.wants.extend(want);
        }
        if menu {
            self.song_menu(&resp);
        }
        Around { click, hovered, drag, ..around }
    }

    /// The menu of the current song. It stays on that song when the next one starts.
    pub(super) fn song_menu(&mut self, resp: &egui::Response) {
        // egui would make a place for clicks out of one that is none.
        if !resp.sense.senses_click() && !resp.context_menu_opened() {
            return;
        }
        if resp.secondary_clicked() {
            self.menu_song = self.current.clone();
        }
        let Some(track) = &self.menu_song else { return };
        let mut action = None;
        let is_open = resp.secondary_clicked() || resp.context_menu_opened();
        let list = is_open.then(|| self.list_in_menu()).flatten();
        let ctx = TrackCtx { is_picked: None, playing_list: list.as_deref(), liked: &self.liked_ids, playlists: &self.playlists, playing: self.playing, bars: self.viz, downloads: &self.downloads, offline: self.offline, lrclib_off: self.cfg.songs_without_lrclib(), lrclib_shown: self.song_of_lrclib(), remove_at: None, can_move: false, last: 0, drags: false, list: None, in_queue: None, nth: None, next: None, notes: None, rows: self.rows };
        let liked = self.liked_ids.contains(&track.id);
        resp.context_menu(|ui| with_look(popup_look(), || track_menu(ui, track, liked, &ctx, &mut action)));
        self.wants.extend(action.map(|chosen| Want::Track(Box::new(chosen))));
    }

    pub(super) fn carry_out_wants(&mut self) {
        for want in std::mem::take(&mut self.wants) {
            self.carry_out(want);
        }
    }

    pub(super) fn open_jam(&mut self) {
        if self.queue_is_in_drawer() {
            return self.open_drawer(Drawer::Jam);
        }
        self.queue_open = true;
        self.jam_tab = true;
    }

    pub(super) fn carry_out(&mut self, want: Want) {
        match want {
            Want::Play => self.toggle_play(),
            Want::Previous => self.previous(),
            Want::Next => self.advance(false),
            Want::Shuffle => self.toggle_shuffle(),
            Want::Repeat => self.cycle_repeat(),
            Want::Volume(vol) => self.set_volume(vol),
            Want::Mute => self.toggle_mute(),
            Want::Like(id, liked) => self.set_liked(id, liked),
            Want::Queue if self.has_queue_level() => self.toggle_queue_level(),
            Want::Queue if self.queue_is_in_drawer() => self.open_drawer(Drawer::Queue),
            Want::Queue => self.queue_open = !self.queue_open,
            Want::Detail => self.now_open = !self.now_open,
            Want::Jam => self.open_jam(),
            Want::Open(what) => self.open_drawer(what),
            Want::Wall(kind) if self.shows_wall(kind) => self.close_wall(),
            Want::Wall(kind) => self.open_wall(kind),
            Want::Settings => {
                self.profile_menu_open = true;
                self.profile_menu_button = None;
            }
            Want::Track(chosen) => self.apply_track_action(chosen.0, chosen.1),
            Want::Artist(artist) => self.open_artist(artist.id, Some(artist)),
            Want::Album(album) => self.open_playlist_from(&album.as_playlist()),
            Want::Load(play, by) => self.load_current(play, by),
            Want::From { index, id, at } => self.play_from(index, id, at),
            Want::Jump { index, id } if self.has_song(index, id) => self.queue_jump(index),
            Want::Remove { index, id } if self.has_song(index, id) => self.queue_remove(index),
            Want::Jump { .. } | Want::Remove { .. } => {}
            Want::ClearQueue => self.clear_queue(),
            Want::ToPlaying => self.go_to_playing(),
            Want::LeaveJam => self.jam_leave(Some("You left the jam".into())),
        }
    }

    fn piece_content(&mut self, ui: &mut Ui, cell: Rect, rows: Rows) {
        self.rows = rows;
        let page = ui.max_rect();
        let reach = |padding: f32| padding.clamp(0.0, SCROLL_BAR_REACH) as i8;
        let pad = egui::Margin { left: reach(page.left() - cell.left()), right: reach(cell.right() - page.right()), top: 0, bottom: 0 };
        let mut ui = ui.new_child(UiBuilder::new().max_rect(page + pad));
        let list = self.open_playlist.as_ref().filter(|_| self.view == Page::Playlists).map(|open| open.uuid.clone());
        let id = self.page_id();
        let mut area = egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]).drag_to_scroll(self.drags_page(ui.ctx()));
        self.leave_selection(list.as_deref());
        self.leave_sought(&ui, list.as_deref());
        let grows = std::mem::take(&mut self.page_grows);
        let kept = self.refresh.take_scroll(list.as_deref(), grows).or_else(|| self.shrink.after_growth(id, grows, page.height()));
        if let Some(offset) = kept.or_else(|| self.shrink.end_of(id, page.height())) {
            area = area.vertical_scroll_offset(offset);
        }
        let mut shown = area.show(&mut ui, |ui| {
            egui::Frame::new().inner_margin(pad).show(ui, |ui| match self.view {
                Page::Search => self.search_view(ui),
                Page::Playlists => self.playlists_view(ui),
                Page::Artist => self.artist_view(ui),
                Page::Import => self.import_view(ui),
                Page::Rewind => self.rewind_view(ui),
            });
            ui.add_space(8.0);
        });
        self.scroll_song_drag(ui.ctx(), &mut shown);
        self.refresh.scrolled_to(list.as_deref(), shown.state.offset.y);
        self.sought_scrolled_to(ui.ctx(), shown.state.offset.y);
        self.shrink.report(ui.ctx(), id, &shown);
    }
}

/// Paints the background of a cell with `fill` and gives the [`Ui`] for its `content`, clipped so that
/// nothing can spill over the edges of the background. `ground` is what there is with the background.
#[allow(clippy::too_many_arguments)]
fn section(ui: &Ui, name: &str, style: &Style, fill: Option<Color32>, ground: Ground, rect: Rect, content: Rect, layout: Layout) -> Ui {
    let l = file_look();
    let clip = if let Some(fill) = fill {
        let radius = corner(style.radius);
        let edge = edge_on(style.border_color, ground);
        ui.painter().rect_filled(rect, radius, fill);
        ui.painter().rect_stroke(rect, radius, egui::Stroke::new(style.border.unwrap_or(l.border), edge), egui::StrokeKind::Inside);
        // clip at the vertical padding, so scrolled content never runs into the
        // rounded corners; sideways only the border is kept free
        let inner = inside(rect, &style.padding, ui.ctx().screen_rect().size());
        Rect::from_x_y_ranges(rect.x_range().shrink(2.0), inner.y_range())
    } else {
        // (without a card there is no edge to keep free: only keep it on screen)
        rect.expand(SPILL)
    };
    // Not a child of `ui`: those are numbered in the order they come, and lose what egui
    // remembers of them when another cell comes or goes.
    let builder = UiBuilder::new()
        .layer_id(ui.layer_id())
        .max_rect(content)
        .layout(layout)
        .style(ui.style().clone());
    let mut child = Ui::new(ui.ctx().clone(), piece_id(name), builder);
    child.set_clip_rect(clip.intersect(ui.clip_rect()));
    child.set_opacity(ui.opacity());
    child
}

/// The same in both views, so that a control stays one when the detail view opens around it.
fn piece_id(name: &str) -> Id {
    Id::new(("piece", name))
}

fn corner(radius: Option<f32>) -> CornerRadius {
    CornerRadius::same(radius.unwrap_or(look().radius).round() as u8)
}

/// The relief, and the cover with a reflection and a shadow, spill over what surrounds them.
fn reaches_beyond_itself(piece: &Piece) -> bool {
    piece.element == Element::Relief || casts_reflection(piece)
}

fn casts_reflection(piece: &Piece) -> bool {
    matches!(piece.options, Options::Cover { effects: true, .. }) && piece.style.background.is_none()
}

/// The first cover that is mirrored on the same card as this drawing.
fn mirrored_cover(drawing: &Drawing) -> Option<(&Cell, &Piece)> {
    drawing.cells.iter().find_map(|cell| match &cell.what {
        What::Group(inner, GroupStyle(style)) if style.background.is_none() => mirrored_cover(inner),
        What::Group(..) => None,
        What::Piece(piece) => casts_reflection(piece).then_some((cell, piece)),
    })
}

/// Where an element that needs `size` with its padding lies in its cell.
fn content_rect(cell: Rect, size: Vec2, piece: &Piece, window: Vec2) -> Rect {
    let room = inside(cell, &piece.style.padding, window);
    aligned(room, size - (cell.size() - room.size()), piece)
}

/// Where an element of `size` lies in its room.
fn aligned(room: Rect, size: Vec2, piece: &Piece) -> Rect {
    let is_text = matches!(piece.element, Element::Title | Element::Artist | Element::Time | Element::Status)
        || matches!(piece.options, Options::Nav { style: NavStyle::Text, .. });
    let along = |room: Rangef, length: f32, align: Align| {
        let length = length.min(room.span());
        let start = match align {
            Align::Start => room.min,
            Align::Center => room.min + (room.span() - length) / 2.0,
            Align::End => return Rangef::new(room.max - length, room.max),
        };
        Rangef::new(start, start + length)
    };
    let style = &piece.style;
    // Text gets the whole room where it can: some letters reach a little beyond their own width.
    let x = if is_text && style.align == Align::Start { room.x_range() } else { along(room.x_range(), size.x, style.align) };
    Rect::from_x_y_ranges(x, along(room.y_range(), size.y, style.valign))
}

fn place_of(placed: &[Placed], cell: &Cell) -> Option<Rect> {
    placed.iter().find(|placed| placed.cell.name == cell.name).map(|placed| placed.rect)
}

/// From the cell to its left to the one to its right.
fn free_beside(rect: Rect, placed: &[Placed]) -> Rangef {
    let others = || placed.iter().map(|other| other.rect).filter(|other| other.y_range().intersects(rect.y_range()));
    let left = others().map(|other| other.right()).filter(|right| *right < rect.left() + 0.1).fold(f32::NEG_INFINITY, f32::max);
    let right = others().map(|other| other.left()).filter(|left| *left > rect.right() - 0.1).fold(f32::INFINITY, f32::min);
    Rangef::new(left, right)
}

/// The names of all titles, each with the smallest group around it that has the song's cover too, or else just
/// the smallest.
fn titles(drawing: &Drawing) -> Vec<(&str, Option<&str>)> {
    fn collect<'a>(drawing: &'a Drawing, around: &mut Vec<(&'a str, &'a Drawing)>, titles: &mut Vec<(&'a str, Option<&'a str>)>) {
        for cell in &drawing.cells {
            match &cell.what {
                What::Piece(piece) if piece.element == Element::Title => titles.push((&cell.name, song_group(around))),
                What::Piece(_) => {}
                What::Group(inner, _) => {
                    around.push((&cell.name, inner));
                    collect(inner, around, titles);
                    around.pop();
                }
            }
        }
    }
    let mut titles = Vec::new();
    collect(drawing, &mut Vec::new(), &mut titles);
    titles
}

/// Of the groups `around` a title, the largest first.
fn song_group<'a>(around: &[(&'a str, &Drawing)]) -> Option<&'a str> {
    let holds = |drawing: &Drawing, element| has(drawing, &|piece| piece.element == element);
    let with_cover = around.iter().rev().find(|(_, group)| holds(group, Element::Cover) && !holds(group, Element::Content));
    with_cover.or(around.last()).map(|(name, _)| *name)
}

fn family(font: Font) -> FontFamily {
    match font {
        Font::Text => FontFamily::Proportional,
        Font::Strong => ui::strong_family(),
        Font::Display => ui::display_family(),
    }
}

impl App {
    /// The text of an element as its file wants it, or else in its own size and this colour. A `color` in
    /// the file is the text colour of the look already.
    fn styled(&self, ui: &Ui, text: String, piece: &Piece, color: Option<Color32>) -> WidgetText {
        let size = points(piece);
        let seen = self.large_text.seen(&family(piece.font()), size, &text);
        let is_whole = seen == text.len();
        let text = RichText::new(text).size(size);
        let text = match piece.font() {
            Font::Text => text,
            Font::Strong => ui::strong(text),
            Font::Display => ui::display(text),
        };
        let text = match piece.style.color.map(|_| look().text).or(color) {
            Some(color) => text.color(color),
            None => text,
        };
        if is_whole {
            return text.into();
        }
        let mut job = WidgetText::from(text).into_layout_job(ui.style(), egui::FontSelection::Default, ui.text_valign());
        // The rest stays in the text for the tooltip, but egui does not lay it out.
        job.sections[0].byte_range.end = seen;
        job.into()
    }
}

fn is_fit(piece: &Piece) -> bool {
    piece.style.size == Some(TextSize::Fit)
}

fn points(piece: &Piece) -> f32 {
    match (piece.style.size, piece.element) {
        (Some(TextSize::Points(size) | TextSize::Fitted(size)), _) => size,
        (_, Element::Title) => player::TITLE,
        (_, Element::Artist) => player::ARTIST,
        (_, Element::Status) => player::STATUS,
        (_, Element::Time) => player::TIME,
        (_, Element::Lyrics) => detail::LINE,
        _ => 0.0,
    }
}

fn text_size(ui: &Ui, text: WidgetText, width: f32) -> Vec2 {
    text.into_galley(ui, Some(egui::TextWrapMode::Truncate), width, egui::TextStyle::Body).size()
}

/// Tracks add up to a hair less than asked for, and the text would end in "…".
fn with_a_hair(size: Vec2, room: f32) -> Vec2 {
    vec2((size.x + 0.01).min(room), size.y)
}

/// Where something opens that belongs to `rect`, and which of its corners lies there: below it,
/// or above it if there is more room, and towards the middle of the window.
pub fn beside(rect: Rect, window: Rect) -> (Pos2, Align2) {
    let below = window.bottom() - rect.bottom() >= rect.top() - window.top();
    let (y, vertical) = if below { (rect.bottom() + 8.0, egui::Align::Min) } else { (rect.top() - 8.0, egui::Align::Max) };
    let right = rect.center().x > window.center().x;
    let (x, horizontal) = if right { (rect.right(), egui::Align::Max) } else { (rect.left(), egui::Align::Min) };
    (pos2(x, y), Align2([horizontal, vertical]))
}

#[cfg(test)]
pub(in crate::app) mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use eframe::egui::{self, pos2, vec2, Color32, Event, PointerButton, Pos2, Rect};

    use super::super::settings_view::SCALES;
    use super::super::test_app::{song, Drawn, TestApp};
    use super::super::{App, View as Page};
    use crate::model::{ArtistPage, Playlist, SearchResults};
    use crate::net::Cmd;
    use crate::relief_gl::State;
    use crate::theme::files::{Found, FLOOD};
    use crate::theme::old::CustomTheme;
    use crate::theme::parts::{ColorName, ColorRef, Shade};
    use crate::theme::read::{read, Background, Design};
    use crate::theme::{element_look, fill_on, look, window_ground};
    use crate::transition::TransitionMode;

    pub const WINDOW: egui::Vec2 = vec2(1440.0, 900.0);
    /// In Glass: the gap between the song and the transport buttons, and the free room right of the song's name.
    pub const FREE: [Pos2; 2] = [pos2(432.0, 844.0), pos2(400.0, 816.0)];
    pub const COVER: Pos2 = pos2(58.0, 844.0);
    const PLAY: Pos2 = pos2(714.0, 833.0);

    pub fn glass() -> TestApp {
        let mut test = TestApp::new(WINDOW);
        test.frame(vec![]);
        test
    }

    /// `main` is the whole section `[main]` and the sections in it.
    pub fn themed(main: &str) -> TestApp {
        let text = format!("format = 2\nname = \"Test\"\n[main]\n{main}");
        let mut test = TestApp::new(WINDOW);
        test.pick(read(&text).unwrap_or_else(|problem| panic!("{problem}")));
        test.frame(vec![]);
        test
    }

    /// With its fonts, once everything that moves has arrived and the shaders of the relief are ready.
    pub fn flood(window: egui::Vec2) -> TestApp {
        let mut test = TestApp::new(window);
        test.app.cfg.theme = FLOOD.into();
        test.app.stage.painter.set_state(State::Works);
        test.frame(vec![]);
        test.wait_for_fonts();
        for _ in 0..5 {
            test.frame(vec![]);
        }
        test
    }

    pub fn place(test: &TestApp, name: &str) -> Rect {
        test.app.rects.places.iter().find(|(own, _)| own == name).unwrap_or_else(|| panic!("there is no {name}")).1
    }

    #[test]
    fn the_time_goes_with_the_front_and_stays_in_its_cell() {
        for window in [WINDOW, vec2(1800.0, 640.0), vec2(960.0, 600.0)] {
            let mut test = flood(window);
            for share in [0.0, 0.5, 1.0_f32] {
                test.app.position = 200.0 * f64::from(share);
                arrive(&mut test);
                let time = only(&test.frame(vec![]), &test.app.time().unwrap());
                let cell = place(&test, "time");
                let front = share * window.x;
                let half = time.width() / 2.0;
                let wanted = front.clamp(cell.left() + half, cell.right() - half);
                assert!((time.center().x - wanted).abs() < 1.5, "{window:?}, {share}: {time:?} in {cell:?}");
            }
        }
        let mut test = glass();
        assert_eq!(test.app.front, None);
        test.app.cfg.theme = FLOOD.into();
        arrive(&mut test);
        assert_eq!(test.app.front, Some(720.0));
        test.app.current = None;
        test.app.duration = 0.0;
        arrive(&mut test);
        assert_eq!(test.app.front, Some(0.0), "without a song");
    }

    /// The front glides to its place.
    fn arrive(test: &mut TestApp) {
        for _ in 0..20 {
            test.frame(vec![]);
        }
    }

    #[test]
    fn a_time_that_fills_its_cell_can_follow_the_flood_at_every_width() {
        let file = include_str!("../../theme/flood.toml");
        let (without_fonts, _) = file.split_once("[fonts]").unwrap();
        let text = format!("{without_fonts}{}", &file[file.find("[shape]").unwrap()..])
            .replace("size = \"fit\"", "size = 40")
            .replace("artist status time  controls", "time artist status controls");
        for padding in ["", "padding = [\"0\", \"1.3vw\"]\n"] {
            let design = text.replace("[main.time]\n", &format!("[main.time]\n{padding}"));
            for scale in [1.0, 1.1, 1.25] {
                let mut test = TestApp::new(WINDOW);
                test.pick(read(&design).unwrap_or_else(|problem| panic!("{problem}")));
                test.pixels_per_point = scale;
                test.app.position = 0.0;
                for step in 0..700 {
                    test.window = vec2((640.0 + step as f32 * 1.1).round() + 0.1 * (step % 10) as f32, 600.0);
                    test.frame(vec![]);
                }
                let time = only(&test.frame(vec![]), "0:00 / 3:20");
                assert!(place(&test, "time").expand(1.0).contains_rect(time), "{time:?} at {scale}");
            }
        }
    }

    #[test]
    fn a_time_in_a_column_of_its_own_width_is_whole_in_every_second() {
        for fonts in ["", "[fonts]\ntext = { family = \"Onest\" }\n", "[fonts]\ntext = { family = \"Unbounded\" }\n"] {
            for align in ["start", "center", "end"] {
                let mut test = TestApp::new(WINDOW);
                let design = format!(
                    "format = 2\nname = \"Test\"\n{fonts}[main]\ncolumns = [\"1fr\", \"auto\"]\nrows = [\"44\", \"1fr\", \"88\"]\n\
                     layout = \"\"\"\nsettings settings\ncontent content\ncontrols time\n\"\"\"\n[main.time]\nalign = \"{align}\""
                );
                test.pick(read(&design).unwrap_or_else(|problem| panic!("{problem}")));
                test.wait_for_fonts();
                let mut cells = Vec::new();
                for second in 0..200 {
                    test.app.position = f64::from(second);
                    let drawn = test.frame(vec![]);
                    let time = only(&drawn, &format!("{} / 3:20", crate::model::format_duration(f64::from(second))));
                    let cell = place(&test, "time");
                    assert!(cell.expand(1.0).contains_rect(time), "{time:?} in {cell:?}, {fonts}");
                    let free = [time.left() - cell.left(), cell.right() - time.right()];
                    let at_the_edge = match align {
                        "start" => free[0] < 2.0,
                        "end" => free[1] < 2.0,
                        _ => (free[0] - free[1]).abs() < 3.0,
                    };
                    assert!(at_the_edge, "{align}: {time:?} in {cell:?}, {fonts}");
                    cells.push(cell);
                }
                assert!(cells.windows(2).all(|two| two[0] == two[1]), "the cell moves with the digits, {fonts}");
            }
        }
    }

    #[test]
    fn a_time_without_enough_room_is_the_place_in_the_song_alone() {
        for (window, shown) in [(WINDOW, "1:40 / 3:20"), (vec2(480.0, 300.0), "1:40")] {
            let mut test = flood(window);
            test.app.current.as_mut().unwrap().artist.as_mut().unwrap().name = "Saffron Drive".into();
            test.frame(vec![]);
            let drawn = test.frame(vec![]);
            assert_eq!(drawn.containing("1:40"), drawn.texts(shown), "{window:?}");
            assert_eq!(drawn.texts(shown).len(), 1, "{window:?}");
        }
    }

    #[test]
    fn the_icons_of_flood_end_where_the_cover_does() {
        for window in [WINDOW, vec2(1800.0, 640.0), vec2(960.0, 600.0)] {
            let mut test = flood(window);
            let last = only(&test.frame(vec![]), crate::ui::icons::ARROWS_OUT_SIMPLE);
            let cover = place(&test, "cover");
            // The drawing in the icon ends 3 points before the icon.
            assert!((last.right() - cover.right()).abs() < 3.5, "{last:?}, {cover:?}");
        }
    }

    #[test]
    fn the_note_about_being_offline_covers_nothing_in_flood() {
        for window in [WINDOW, vec2(960.0, 600.0), vec2(480.0, 300.0)] {
            let mut test = flood(window);
            test.app.offline = true;
            test.open_songs(4);
            for _ in 0..3 {
                test.frame(vec![]);
            }
            let drawn = test.frame(vec![]);
            let note = only(&drawn, "Offline · downloads play");
            let below: Vec<Rect> = drawn.containing("").into_iter().filter(|text| *text != note && text.intersects(note)).collect();
            assert!(below.is_empty(), "{note:?} on {below:?} in {window:?}");
        }
    }

    #[test]
    fn the_note_about_being_offline_is_beside_the_settings_of_a_library() {
        for is_open in [false, true] {
            let mut test = themed("columns = [\"auto\", \"1fr\"]\nrows = [\"1fr\", \"88\"]\nlayout = \"\"\"\nnav content\ncontrols controls\n\"\"\"");
            test.app.cfg.sidebar_expanded = is_open;
            test.app.offline = true;
            for _ in 0..20 {
                test.frame(vec![]);
            }
            let note = only(&test.frame(vec![]), "Offline · downloads play");
            let settings = test.app.rects.settings.unwrap();
            assert!(note.left() > settings.right() && (note.center().y - settings.center().y).abs() < 3.0, "{note:?}, {settings:?}");
        }
    }

    #[test]
    fn the_sung_line_of_flood_lies_right_below_the_cover() {
        for window in [WINDOW, vec2(1000.0, 1200.0), vec2(960.0, 1080.0), vec2(960.0, 600.0)] {
            let test = flood(window);
            let [cover, line] = ["cover", "lyrics"].map(|name| place(&test, name));
            assert!((line.top() - cover.top() - cover.width()).abs() < 1.0, "{line:?} below {cover:?} in {window:?}");
        }
    }

    #[test]
    fn a_long_sung_line_of_flood_is_whole() {
        for window in [WINDOW, vec2(1800.0, 640.0), vec2(960.0, 600.0)] {
            let mut test = flood(window);
            let line = "just the pulse of a song that carries us through";
            test.app.lyrics_view.clear();
            test.app.lyrics = Some(crate::model::Lyrics { word_times: Vec::new(), plain: String::new(), synced: vec![(0.0, line.into())] });
            test.frame(vec![]);
            let drawn = test.frame(vec![]);
            let is_cut_off = drawn.shapes.iter().find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == line => Some(text.galley.elided),
                _ => None,
            });
            assert_eq!(is_cut_off, Some(false), "{window:?}");
        }
    }

    /// The names in song rows with these artists, and whether each ends in "…".
    fn names_in_rows(window: egui::Vec2, title: &str, artists: &[&str]) -> Vec<(String, bool)> {
        let mut test = flood(window);
        test.open_songs(4);
        let track = &mut test.songs()[0];
        track.title = title.into();
        let first = track.artist.clone().unwrap();
        track.artists = Some(artists.iter().map(|name| crate::model::Artist { name: (*name).into(), ..first.clone() }).collect());
        track.artist = track.artists.as_ref().unwrap().first().cloned();
        test.frame(vec![]);
        let drawn = test.frame(vec![]);
        let row = only(&drawn, title);
        let end = place(&test, "content").right() - 118.0;
        drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if (text.visual_bounding_rect().center().y - row.center().y).abs() < 5.0 && text.pos.x > row.left() + 1.0 => {
                let rect = text.visual_bounding_rect();
                (rect.left() < end).then(|| {
                    assert!(rect.right() <= clipped.clip_rect.right() + 0.5 && rect.right() <= end + 0.5, "{:?} is cut at {end}: {rect:?}", text.galley.text());
                    (text.galley.text().to_owned(), text.galley.elided)
                })
            }
            _ => None,
        }).collect()
    }

    #[test]
    fn names_that_do_not_fit_into_a_song_row_end_in_dots() {
        let title = "Midnight Skyline Boulevard";
        for window in [vec2(1000.0, 1200.0), vec2(960.0, 600.0), vec2(480.0, 800.0)] {
            for artists in [&["The Saffron Drive Orchestra and Choir"][..], &["Neon Orchard", "The Saffron Drive Orchestra and Choir", "Third"], &["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X"]] {
                let names = names_in_rows(window, title, artists);
                let (last, before) = names.split_last().unwrap_or_else(|| panic!("no name in {window:?}"));
                assert!(last.1 || last.0.ends_with('…'), "{names:?} in {window:?}");
                assert!(before.iter().all(|(_, is_cut_off)| !is_cut_off), "{names:?} in {window:?}");
            }
        }
        let whole = names_in_rows(WINDOW, title, &["Neon Orchard", "Third"]);
        assert_eq!(whole, ["Neon Orchard", ", ", "Third"].map(|name| (name.to_owned(), false)));
    }

    #[test]
    fn a_long_artist_ends_in_dots_below_the_large_title_of_flood() {
        const LONG: &str = "The Saffron Drive Orchestra and Choir of the Northern Harbour Cities and the Islands beyond them, \
                            with the Brass Band of the Old Lighthouse and everyone who came along";
        let playing = |mut test: TestApp, artists: &[&str]| {
            let track = test.app.current.as_mut().unwrap();
            let named = |(id, name): (u64, &&str)| crate::model::Artist { id, name: (*name).into(), ..track.artist.clone().unwrap() };
            let artists: Vec<_> = (50..).zip(artists).map(named).collect();
            track.artist = artists.first().cloned();
            track.artists = Some(artists);
            test.frame(vec![]);
            let drawn = test.frame(vec![]);
            let cell = place(&test, "artist");
            let names: Vec<(String, bool, Rect)> = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if cell.contains(text.visual_bounding_rect().left_center() + vec2(1.0, 0.0)) => {
                    Some((text.galley.text().to_owned(), text.galley.elided, text.visual_bounding_rect()))
                }
                _ => None,
            }).collect();
            (test, cell, names)
        };
        for window in [WINDOW, vec2(1000.0, 1200.0), vec2(960.0, 600.0), vec2(480.0, 800.0)] {
            for artists in [&[LONG][..], &["Neon", LONG], &["Neon", LONG, "Third"]] {
                let (mut test, cell, names) = playing(flood(window), artists);
                let (text, is_cut_off, shown) = names.last().unwrap_or_else(|| panic!("no name in {window:?}"));
                assert!(text.starts_with(LONG) && *is_cut_off, "{names:?} in {window:?}");
                assert!(shown.right() <= cell.right() + 1.0, "{names:?} leave {cell:?} in {window:?}");
                assert_eq!(names.len(), if artists.len() == 1 { 1 } else { 3 }, "{names:?} in {window:?}");
                while test.commands.try_recv().is_ok() {}
                test.click(shown.right_center() - vec2(3.0, 0.0));
                let id = if artists.len() == 1 { 50 } else { 51 };
                let asked = std::iter::from_fn(|| test.commands.try_recv().ok()).any(|cmd| matches!(cmd, crate::net::Cmd::LoadArtist { id: of, .. } if of == id));
                assert!(asked, "a click on {shown:?} in {window:?}");
            }
        }
        let (_, _, names) = playing(flood(WINDOW), &["Neon Orchard", "Third"]);
        assert_eq!(names.iter().map(|(name, is_cut_off, _)| (name.as_str(), *is_cut_off)).collect::<Vec<_>>(), [("Neon Orchard", false), (", ", false), ("Third", false)]);
        let (_, _, names) = playing(glass(), &[LONG]);
        assert!(!names[0].1, "Glass stays as it is");
    }

    #[test]
    fn a_name_that_is_cut_off_still_leads_to_its_artist() {
        let mut test = flood(vec2(1000.0, 1200.0));
        test.open_songs(4);
        let name = "The Saffron Drive Orchestra and Choir";
        let track = &mut test.songs()[0];
        track.title = "Midnight Skyline Boulevard".into();
        track.artist.as_mut().unwrap().name = name.into();
        test.frame(vec![]);
        let shown = only(&test.frame(vec![]), name);
        while test.commands.try_recv().is_ok() {}
        test.click(shown.right_center() - vec2(3.0, 0.0));
        let asked = std::iter::from_fn(|| test.commands.try_recv().ok()).any(|cmd| matches!(cmd, crate::net::Cmd::LoadArtist { id: 11, .. }));
        assert!(asked, "a click on {shown:?}");
    }

    #[test]
    fn a_long_title_gets_the_room_that_the_artist_leaves() {
        let title = "A title that needs more than its own share of this row of songs, though not all of it, right";
        let names = names_in_rows(WINDOW, title, &["Neon"]);
        assert_eq!(names, [("Neon".to_owned(), false)]);
        let mut test = flood(WINDOW);
        test.open_songs(4);
        test.songs()[2].title = title.into();
        test.frame(vec![]);
        let drawn = test.frame(vec![]);
        let title = drawn.shapes.iter().find_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) if text.galley.text() == title => Some((text.galley.elided, text.galley.size().x)),
            _ => None,
        }).unwrap();
        let room = place(&test, "content").width() - 50.0 - 118.0;
        assert!(title.1 > 0.6 * room, "{title:?} in {room}");
    }

    #[test]
    fn a_song_row_has_title_and_artist_on_one_line() {
        let mut test = flood(WINDOW);
        test.open_songs(4);
        let long = "A title that is so long that nobody could ever read all of it in one row of a list of songs, not even in a wide window";
        test.songs()[2].title = long.into();
        test.frame(vec![]);
        let drawn = test.frame(vec![]);
        let page = place(&test, "content");
        let [short, artist] = ["Song 4", "Artist 4"].map(|text| only(&drawn, text));
        assert!((short.center().y - artist.center().y).abs() < 3.0, "{short:?}, {artist:?}");
        assert!((7.0..16.0).contains(&(artist.left() - short.right())), "{short:?}, {artist:?}");

        let covers: Vec<Rect> = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(shape) if shape.rect.size() == egui::Vec2::splat(36.0) => Some(shape.rect),
            _ => None,
        }).collect();
        assert_eq!(covers.len(), 4);
        assert!(covers.windows(2).all(|two| two[1].top() - two[0].top() == 46.0), "{covers:?}");
        assert!((covers[3].center().y - short.center().y).abs() < 3.0, "{covers:?}, {short:?}");

        let title = only(&drawn, long);
        let next = only(&drawn, "Artist 3");
        // The heart begins 107 points before the right edge.
        assert!(next.left() > title.right() && next.right() < page.right() - 107.0, "{next:?}");
        assert!(page.right() - 107.0 - next.right() < 40.0, "the title takes all the room: {next:?} in {page:?}");
        assert!(!drawn.contains("Album 3") && drawn.texts("4").is_empty(), "neither album nor number");
    }

    #[track_caller]
    pub fn only(drawn: &Drawn, text: &str) -> Rect {
        let found = drawn.texts(text);
        assert_eq!(found.len(), 1, "\"{text}\" at {found:?}");
        found[0]
    }

    #[test]
    fn a_flooded_view_lies_on_the_dark_colour() {
        for window in [WINDOW, vec2(960.0, 600.0), vec2(700.0, 500.0), vec2(480.0, 300.0)] {
            let mut test = TestApp::new(window);
            test.app.cfg.fluid_backdrop = true;
            test.pick(read(include_str!("../../theme/testdata/flooded.toml")).unwrap_or_else(|problem| panic!("{problem}")));
            for _ in 0..30 {
                test.frame(vec![]);
            }
            let grounds: Vec<Color32> = test.frame(vec![]).shapes.iter().filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) if rect.rect.size() == window && rect.fill != Color32::TRANSPARENT => Some(rect.fill),
                _ => None,
            }).collect();
            assert_eq!(grounds, [Color32::from_rgb(0x1b, 0x10, 0x30)], "{window:?}");
        }
    }

    #[test]
    fn a_panel_in_a_flooded_view_is_painted_so_that_text_fits_on_it() {
        let mid = ColorRef { base: ColorName::Shade(Shade::Mid), opacity: 1.0 };
        let text = include_str!("../../theme/testdata/flooded.toml").replacen("[main.foot]\n", "[main.foot]\nbackground = \"mid\"\n", 1);
        let mut test = TestApp::new(WINDOW);
        test.pick(read(&text).unwrap_or_else(|problem| panic!("{problem}")));
        test.frame(vec![]);
        let drawn = test.frame(vec![]);
        let is_painted = |color: Color32| {
            drawn.shapes.iter().any(|clipped| matches!(&clipped.shape, egui::Shape::Rect(rect) if rect.fill == color && rect.rect.width() > 900.0))
        };
        let (painted, ground) = fill_on(mid, window_ground(Background::Flood));
        assert!(is_painted(painted) && !is_painted(Color32::from_rgb(0x5b, 0x3f, 0x9e)), "{painted:?}");
        assert_eq!(element_look(None, ground).background, painted);
    }

    #[test]
    fn a_click_on_the_bar_opens_the_detail_view() {
        for spot in FREE.into_iter().chain([COVER]) {
            let mut test = glass();
            test.click(spot);
            assert!(test.app.now_open, "{spot:?}");
            test.click(spot);
            assert!(!test.app.now_open, "{spot:?}, again");
        }
    }

    #[test]
    fn a_click_on_the_bar_without_a_song_does_nothing() {
        let mut test = glass();
        test.app.current = None;
        test.click(FREE[0]);
        assert!(!test.app.now_open);
    }

    #[test]
    fn a_click_on_a_button_in_the_bar_does_not() {
        let mut test = glass();
        // While a song loads, the app itself remembers whether it is to play.
        test.app.loading = Some(2);
        test.app.autoplay = true;
        test.click(PLAY);
        assert!(!test.app.playing, "the play button was missed");
        assert!(!test.app.now_open);
    }

    #[test]
    fn play_can_be_clicked_in_every_window() {
        for window in [(960.0, 600.0), (480.0, 300.0), (400.0, 240.0), (300.0, 200.0), (200.0, 160.0)] {
            for detail in [false, true] {
                let mut test = TestApp::new(window.into());
                test.app.now_open = detail;
                // While a song loads, the app itself remembers whether it is to play.
                test.app.loading = Some(2);
                test.app.autoplay = true;
                test.frame(vec![]);
                let drawn = test.frame(vec![]);
                let play = only(&drawn, crate::ui::icons::PAUSE).center();
                assert!(Rect::from_min_size(Pos2::ZERO, window.into()).contains(play), "{window:?}: {play:?}");
                test.click(play);
                assert!(!test.app.playing, "{window:?}, detail view {detail}: missed at {play:?}");
                assert_eq!(test.app.now_open, detail, "{window:?}");
            }
        }
    }

    #[test]
    fn the_names_in_the_bar_lead_to_the_album_and_the_artist() {
        let mut test = glass();
        let title = only(&test.frame(vec![]), "Song 2");
        test.click(title.center());
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.title.as_str()), Some("Album 2"));

        let mut test = glass();
        let artist = only(&test.frame(vec![]), "Artist 2");
        test.click(artist.center());
        assert!(test.app.view == Page::Artist);
        assert!(!test.app.now_open);
    }

    #[test]
    fn the_song_in_the_bar_has_a_menu_on_the_right_button() {
        for spot in [COVER, FREE[1]] {
            let mut test = glass();
            let drawn = test.press(spot, PointerButton::Secondary);
            assert!(drawn.contains("Add to queue"), "{spot:?}");
            assert!(!test.app.now_open);
        }
        let mut test = glass();
        assert!(!test.press(FREE[0], PointerButton::Secondary).contains("Add to queue"));
    }

    #[test]
    fn the_cover_shows_where_a_click_opens_the_detail_view() {
        let open = |test: &mut TestApp, pointer: Pos2| {
            test.frame(vec![Event::PointerMoved(pointer)]);
            let icon = test.frame(vec![]).texts(crate::ui::icons::ARROWS_OUT_SIMPLE);
            assert!(icon.iter().all(|icon| icon.center().distance(COVER) < 2.0), "{icon:?}");
            icon.len()
        };
        let mut test = glass();
        for spot in FREE.into_iter().chain([COVER]) {
            assert_eq!(open(&mut test, spot), 1, "{spot:?}");
        }
        assert_eq!(open(&mut test, PLAY), 0);
        assert_eq!(open(&mut test, WINDOW.to_pos2() / 2.0), 0);
    }

    #[test]
    fn the_wheel_over_the_volume_changes_it() {
        let mut test = glass();
        test.app.cfg.volume = 0.5;
        let wheel = Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: vec2(0.0, 1.0), modifiers: Default::default() };
        let slider = pos2(1310.0, 844.0);
        test.frame(vec![Event::PointerMoved(slider)]);
        test.frame(vec![Event::PointerMoved(slider), wheel]);
        assert!((test.app.cfg.volume - 0.53).abs() < 0.001, "{}", test.app.cfg.volume);
    }

    #[test]
    fn a_closed_queue_takes_no_room() {
        let mut test = themed("columns = [\"1fr\", \"auto\"]\nrows = [\"1fr\", \"88\"]\nlayout = \"\"\"\ncontent queue\ncontrols settings\n\"\"\"");
        assert!(!test.frame(vec![]).contains("Next up"));
        let closed = test.app.rects.settings.unwrap();
        test.app.queue_open = true;
        assert!(test.frame(vec![]).contains("Next up"));
        let open = test.app.rects.settings.unwrap();
        // The button starts its column, and only the queue makes that one wider.
        assert_eq!((closed.right(), open.left()), (WINDOW.x, WINDOW.x - 310.0));
    }

    #[test]
    fn a_settings_button_without_room_is_not_the_first() {
        let mut test = themed("columns = [\"1fr\", \"240\"]\nrows = [0, \"1fr\", \"88\"]\nlayout = \"\"\"\nnav nav\ncontent nav-2\ncontrols nav-2\n\"\"\"");
        test.frame(vec![]);
        let settings = test.app.rects.settings.unwrap();
        assert!(settings.left() >= WINDOW.x - 252.0, "{settings:?} belongs to the library that nobody can see");
    }

    #[test]
    fn library_and_queue_are_wider_with_more_padding() {
        // Where the column between them starts and ends.
        let between = |nav: f32, queue: f32| {
            let ends = ["start", "end"].map(|align| {
                let mut test = themed(&format!(
                    "columns = [\"auto\", \"1fr\", \"auto\"]\nrows = [\"44\", \"1fr\", \"88\"]\n\
                     layout = \"\"\"\nnav settings queue\nnav content queue\nnav controls queue\n\"\"\"\n\
                     [main.settings]\nalign = \"{align}\"\n[main.nav]\npadding = [12, {nav}]\n[main.queue]\npadding = [12, {queue}]"
                ));
                test.app.queue_open = true;
                let drawn = test.frame(vec![]);
                let chevron = only(&drawn, crate::ui::icons::CARET_DOUBLE_RIGHT);
                assert!((chevron.center().x - (56.0 + 2.0 * nav) / 2.0).abs() < 1.0, "{chevron:?} is not in the middle");
                test.app.rects.settings.unwrap()
            });
            (ends[0].left(), WINDOW.x - ends[1].right())
        };
        assert_eq!(between(8.0, 10.0), (72.0 + 12.0, 330.0 + 12.0));
        assert_eq!(between(30.0, 40.0), (116.0 + 12.0, 390.0 + 12.0));
        assert_eq!(between(0.0, 0.0), (56.0 + 12.0, 310.0 + 12.0));
    }

    #[test]
    fn the_padding_of_the_page_is_what_the_file_says() {
        // How far the page and the scroll bar are from the edge; Glass has 26 and 10.
        for (padding, bar) in [(26.0, 10.0), (40.0, 24.0), (10.0, 2.0), (0.0, 2.0)] {
            let mut test = themed(&format!(
                "rows = [\"1fr\", \"88\"]\ncolumns = [\"1fr\", \"44\"]\nlayout = \"content content\\ncontrols settings\"\n\
                 [main.content]\npadding = [18, {padding}]"
            ));
            test.open_songs(100);
            test.frame(vec![]);
            let drawn = test.frame(vec![Event::PointerMoved(pos2(700.0, 400.0))]);
            let rects = || drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(shape) => Some(shape.rect),
                _ => None,
            });
            // The song that plays is marked over the whole width.
            let row = rects().find(|rect| rect.height() == 54.0).unwrap();
            assert_eq!((row.left(), WINDOW.x - row.right()), (padding, padding));
            let right = rects().filter(|rect| rect.width() < 12.0 && rect.height() > 200.0).map(|rect| rect.right()).fold(0.0, f32::max);
            assert_eq!(WINDOW.x - right, bar, "{padding}");
        }
    }

    #[test]
    fn the_queue_closes_at_its_own_button() {
        let mut test = glass();
        test.app.queue_open = true;
        test.frame(vec![]);
        test.click(pos2(1404.0, 94.0));
        assert!(!test.app.queue_open);
    }

    #[test]
    fn headings_are_as_high_wherever_a_theme_puts_the_controls() {
        let above = r#"
            columns = ["1fr"]
            rows = ["42", "1fr", "44"]
            layout = "controls\ncontent\nsettings"
        "#;
        let below = r#"
            columns = ["1fr"]
            rows = ["1fr", "42", "44"]
            layout = "content\ncontrols\nsettings"
        "#;
        // Of the gear, the transport icons and the headings, at each interface size.
        let heights = [
            [24.125, 23.40625, 23.40625],
            [24.125, 24.125, 22.96875],
            [24.125, 23.40625, 22.1875],
            [24.125, 23.40625, 23.40625],
            [24.125, 24.125, 22.96875],
            [24.125, 23.40625, 23.40625],
        ];
        for (name, theme) in [("Glass", None), ("above", Some(above)), ("below", Some(below))] {
            let drawn = SCALES.map(|(scale, _)| {
                let mut test = theme.map_or_else(glass, themed);
                test.ctx.set_zoom_factor(scale);
                test.frame(vec![]);
                assert_eq!(test.ctx.pixels_per_point(), scale);
                [21.0, 20.4, 20.0].map(|size| test.ctx.fonts(|f| f.row_height(&egui::FontId::proportional(size))))
            });
            assert_eq!(drawn, heights, "{name}");
        }
    }

    #[test]
    fn a_font_the_player_does_not_draw_changes_no_other() {
        let height = |ctx: &egui::Context, size| ctx.fonts(|f| f.row_height(&egui::FontId::proportional(size)));
        // Sizes that share their pixels with the artist, the status (the badge "BETA" has this one), the
        // tabs and the large title.
        for (scale, size, drawn_with) in [(1.0, 13.2, 13.0), (0.8, 9.5, 10.5), (1.0, 14.2, 14.0), (1.0, 27.8, 28.0)] {
            let fresh = || {
                let ctx = egui::Context::default();
                // Without the app's text styles: egui asks for those itself, and one has the artist's size.
                crate::ui::setup_fonts(&ctx);
                ctx.set_zoom_factor(scale);
                let _ = ctx.run(egui::RawInput::default(), |_| {});
                ctx
            };
            let settled = |drawn: bool| {
                let mut test = TestApp::new(WINDOW);
                test.app.current = test.app.current.filter(|_| drawn);
                test.app.now_open = drawn;
                test.app.cfg.transition = if drawn { TransitionMode::Crossfade } else { TransitionMode::Off };
                let ctx = fresh();
                test.app.stage_frame(&ctx);
                test.app.settle_fonts(&ctx, &test.app.design.main.wide);
                height(&ctx, size)
            };
            assert_eq!(settled(false), height(&fresh(), size), "{size} without it");
            assert_eq!(settled(true), height(&fresh(), drawn_with), "{size} with it");
            assert_ne!(settled(false), settled(true));
        }
    }

    #[test]
    fn hearts_sit_where_they_did_at_every_interface_size() {
        // How far below the middle: plain and filled in a row, plain and filled in the bar.
        let below = [
            [1.25, 0.625, 0.625, 0.625],
            [0.557, 0.556, 0.559, 1.104],
            [1.0, 1.0, 0.0, 1.0],
            [0.912, 0.909, 1.371, 1.365],
            [1.197, 0.406, 0.4, 0.394],
            [1.005, 0.661, 0.333, 0.672],
        ];
        // Not a size of the settings: only here it matters which of the hearts the bar shows.
        let odd = |filled| ((1.15, "115 %"), [0.877, 0.872, 1.306, filled]);
        for (liked, odd) in [(vec![1, 3], odd(0.432)), (vec![1, 2, 3], odd(1.302))] {
            for ((scale, name), below) in SCALES.into_iter().zip(below).chain([odd]) {
                let mut test = TestApp::new(WINDOW);
                test.app.liked_ids.extend(&liked);
                test.open_songs(30);
                test.ctx.set_zoom_factor(scale);
                assert!(!test.frame(vec![]).texts(crate::ui::icons::HEART).is_empty());
                let hearts = [(17.0, false), (17.0, true), (18.0, false), (18.0, true)].map(|(size, filled)| {
                    let font = crate::ui::heart_font(size, filled);
                    let heart = test.ctx.fonts(|f| f.layout_no_wrap(crate::ui::icons::HEART.into(), font, Color32::WHITE));
                    heart.mesh_bounds.center().y - heart.size().y / 2.0
                });
                assert!(hearts.iter().zip(below).all(|(is, was)| (is - was).abs() < 0.001), "{name}, liked {liked:?}: {hearts:?}, not {below:?}");
            }
        }
    }

    #[test]
    fn the_speaker_lies_on_the_same_pixel_as_before() {
        let mut test = glass();
        test.ctx.set_zoom_factor(1.25);
        test.frame(vec![]);
        let speaker = only(&test.frame(vec![]), crate::ui::icons::SPEAKER_HIGH);
        assert_eq!(speaker.right() * 1.25, 1557.5, "a hair less, and it is drawn a pixel further left");
    }

    #[test]
    fn a_short_volume_slider_is_as_long_at_every_interface_size() {
        for (scale, name) in SCALES {
            let mut test = TestApp::new(vec2(900.0, 640.0));
            test.ctx.set_zoom_factor(scale);
            test.frame(vec![]);
            let speaker = only(&test.frame(vec![]), crate::ui::icons::SPEAKER_HIGH);
            assert!((speaker.right() - 716.41).abs() < 0.02, "{name}: {speaker:?}");
        }
    }

    #[test]
    fn without_a_song_the_status_comes_right_below_the_title() {
        let mut test = glass();
        test.app.current = None;
        test.app.cfg.transition = TransitionMode::Crossfade;
        let drawn = test.frame(vec![]);
        let title = only(&drawn, "Nothing playing");
        let status = only(&drawn, &format!("CROSSFADE {:.1} s", test.app.cfg.crossfade_secs));
        assert!((0.0..12.0).contains(&(status.top() - title.bottom())), "{title:?} {status:?}");
    }

    #[test]
    fn a_click_survives_that_the_queue_opens_in_the_middle_of_it() {
        let mut test = glass();
        test.app.cfg.shuffle = false;
        let shuffle = pos2(628.0, 833.0);
        let button = |pressed| Event::PointerButton { pos: shuffle, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        test.frame(vec![Event::PointerMoved(shuffle)]);
        test.frame(vec![button(true)]);
        test.app.queue_open = true;
        test.frame(vec![]);
        test.frame(vec![button(false)]);
        assert!(test.app.cfg.shuffle);
    }

    #[test]
    fn a_chosen_colour_theme_sets_the_colours_and_goes_again() {
        let blue = CustomTheme {
            id: "blue".into(),
            name: "Blue".into(),
            author: String::new(),
            description: String::new(),
            follow_cover: false,
            accent: Color32::BLUE,
            tint: Color32::BLACK,
            light: 0.0,
            wallpaper: [Color32::BLACK; 3],
        };
        let mut test = glass();
        test.app.themes.found.push(("blue".into(), Found::Design(Arc::new(Design::with_old_colors(blue.clone())))));
        let accent = |test: &mut TestApp| {
            for _ in 0..30 {
                test.frame(vec![]);
            }
            look().accent
        };
        let own = accent(&mut test);
        test.app.cfg.theme = "blue".into();
        assert_eq!(accent(&mut test), Color32::BLUE);
        assert_eq!(*test.app.design, Design::with_old_colors(blue));
        let chosen = test.app.design.clone();
        test.frame(vec![]);
        assert!(Arc::ptr_eq(&chosen, &test.app.design));

        test.app.cfg.theme = crate::theme::files::GLASS.into();
        assert_eq!(accent(&mut test), own);
        assert_eq!(test.app.design, *crate::theme::read::glass());
    }

    const BUTTON_BELOW: &str = "rows = [\"1fr\", \"88\"]\ncolumns = [\"88\", \"1fr\"]\nlayout = \"\"\"\ncontent content\nsettings controls\n\"\"\"";

    #[test]
    fn the_settings_menu_opens_at_its_button() {
        let mut test = glass();
        test.app.profile_menu_open = true;
        test.frame(vec![]);
        let item = only(&test.frame(vec![]), "Sign out");
        assert!(item.top() > 56.0 && item.right() < WINDOW.x && item.left() > WINDOW.x / 2.0, "{item:?}");

        let mut test = themed(BUTTON_BELOW);
        let button = test.app.rects.settings.unwrap();
        test.click(button.center());
        assert!(test.app.profile_menu_open);
        let item = only(&test.frame(vec![]), "Sign out");
        assert!(item.bottom() < button.top() && item.top() > WINDOW.y / 2.0, "{item:?}");
        assert!(item.left() > 0.0 && item.right() < 250.0, "{item:?}");
    }

    const TWICE: &str = "rows = [\"44\", \"1fr\", \"88\"]\ncolumns = [\"300\", \"1fr\", \"300\"]\nlayout = \"\"\"\n\
        search settings search-2\nnav content nav-2\nsettings-2 controls .\n\"\"\"";

    #[test]
    fn each_of_two_settings_buttons_opens_the_menu_beside_itself() {
        let mut test = themed(TWICE);
        for (button, below) in [(pos2(334.0, 22.0), true), (pos2(22.0, 856.0), false), (pos2(334.0, 22.0), true)] {
            test.click(button);
            assert!(test.app.profile_menu_open, "{button:?}");
            let item = only(&test.frame(vec![]), "Sign out");
            assert!(item.left() - button.x < 100.0 && (item.top() < WINDOW.y / 2.0) == below, "{button:?}: {item:?}");
        }
        test.click(pos2(334.0, 22.0));
        assert!(!test.app.profile_menu_open);
    }

    #[test]
    fn the_offline_note_stays_at_the_first_of_two_settings_buttons() {
        let mut test = themed(TWICE);
        test.app.offline = true;
        test.click(pos2(22.0, 856.0));
        test.frame(vec![]);
        let note = only(&test.frame(vec![]), "Offline · downloads play");
        assert!(note.top() < 44.0, "{note:?}");
    }

    #[test]
    fn each_of_two_libraries_folds_out() {
        for i in [0, 1] {
            let mut test = themed(TWICE);
            let chevrons = test.frame(vec![]).texts(crate::ui::icons::CARET_DOUBLE_RIGHT);
            assert_eq!(chevrons.len(), 2);
            test.click(chevrons[i].center());
            assert!(test.app.cfg.sidebar_expanded, "{i}");
        }
    }

    #[test]
    fn each_of_two_search_fields_takes_a_letter_once() {
        let type_in = |test: &mut TestApp| {
            for letter in ["a", "b"] {
                test.frame(vec![Event::Text(letter.into())]);
            }
            std::mem::take(&mut test.app.search_query)
        };
        for field in [pos2(150.0, 22.0), pos2(1290.0, 22.0)] {
            let mut test = themed(TWICE);
            test.app.cfg.recent_searches = vec!["neon".into()];
            test.click(field);
            let recent = only(&test.frame(vec![]), "neon");
            assert!((recent.center().x - field.x).abs() < 150.0, "{field:?}: {recent:?}");
            assert_eq!(type_in(&mut test), "ab", "{field:?}");
        }
        let mut test = themed(TWICE);
        let find = Event::Key { key: egui::Key::F, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND };
        test.app.cfg.recent_searches = vec!["neon".into()];
        test.frame(vec![find]);
        test.frame(vec![]);
        assert!(only(&test.frame(vec![]), "neon").right() < 300.0);
        assert_eq!(type_in(&mut test), "ab");
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() }
    }

    #[test]
    fn a_drag_on_the_seek_bar_goes_on_while_the_view_changes() {
        let [from, to] = [pos2(720.0, 866.0), pos2(800.0, 866.0)];
        let sought = |change: fn(&mut App)| {
            let mut test = glass();
            test.frame(vec![Event::PointerMoved(from)]);
            test.frame(vec![button(from, true)]);
            test.frame(vec![Event::PointerMoved(from + vec2(20.0, 0.0))]);
            assert!(test.app.scrubbing);
            change(&mut test.app);
            test.frame(vec![]);
            assert!(test.app.scrubbing);
            test.frame(vec![Event::PointerMoved(to)]);
            test.frame(vec![button(to, false)]);
            assert!(!test.app.scrubbing);
            test.app.position
        };
        let still = sought(|_| {});
        assert!(still > 110.0, "{still}");
        assert_eq!(sought(|app| app.now_open = true), still);
        assert_eq!(sought(|app| app.queue_open = true), still);
    }

    #[test]
    fn a_drag_ends_without_the_seek_bar() {
        let mut test = glass();
        test.pick(read("format = 2\nname = \"Test\"\n[detail]\nlayout = \"title\"").unwrap());
        let seek = pos2(720.0, 866.0);
        test.frame(vec![Event::PointerMoved(seek)]);
        test.frame(vec![button(seek, true)]);
        test.frame(vec![Event::PointerMoved(seek + vec2(50.0, 0.0))]);
        test.app.now_open = true;
        test.frame(vec![]);
        assert!(test.app.scrubbing, "the button is still down");
        test.frame(vec![button(seek, false)]);
        assert_eq!((test.app.scrubbing, test.app.position), (false, 100.0));
    }

    const ROWS_WITH_COVERS: &str = "columns = [\"1fr\", \"auto\"]\nrows = [\"1fr\", \"88\"]\nlayout = \"\"\"\ncontent queue\ncontrols settings\n\"\"\"\n[main.content]\nrows = \"covers\"";

    /// The pictures of songs that were asked for since the last call.
    fn covers_asked(test: &mut TestApp) -> std::collections::BTreeSet<String> {
        std::iter::from_fn(|| test.commands.try_recv().ok())
            .filter_map(|cmd| match cmd {
                Cmd::Image(url) if url.ends_with("160x160.jpg") => Some(url),
                _ => None,
            })
            .collect()
    }

    fn covers_of(songs: std::ops::RangeInclusive<u64>) -> std::collections::BTreeSet<String> {
        songs.filter_map(|id| song(id).cover_url(crate::app::COVER_ROW)).collect()
    }

    #[test]
    fn rows_with_covers_draw_only_what_is_in_view() {
        let mut test = themed(ROWS_WITH_COVERS);
        test.open_songs(500);
        covers_asked(&mut test);
        let drawn = test.frame(vec![]);
        let shown = (1..=500).filter(|id| !drawn.texts(&format!("Artist {id}")).is_empty()).count();
        assert!((5..=18).contains(&shown), "{shown} songs");
        let mut asked = covers_asked(&mut test);
        assert_eq!(asked, covers_of(1..=60), "the first songs of the list");

        // Down by 200 songs
        let middle = pos2(700.0, 400.0);
        test.frame(vec![Event::PointerMoved(middle)]);
        let wheel = Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -200.0 * 46.0), modifiers: Default::default() };
        test.frame(vec![Event::PointerMoved(middle), wheel]);
        for _ in 0..60 {
            test.frame(vec![]);
        }
        asked.append(&mut covers_asked(&mut test));
        let drawn = test.frame(vec![]);
        let seen: Vec<u64> = (3..=500).filter(|id| !drawn.texts(&format!("Song {id}")).is_empty()).collect();
        let (first, last) = (seen[0], seen[seen.len() - 1]);
        assert!((190..=200).contains(&first) && seen.len() <= 18, "{seen:?}");
        // 800 points are 17 rows.
        assert!(asked.is_superset(&covers_of(first - 17..=last + 17)), "{asked:?} around {seen:?}");
        assert!(asked.is_disjoint(&covers_of(last + 20..=500)), "{asked:?} around {seen:?}");
    }

    /// Turns the wheel at `at` and waits until the page stands still.
    fn scroll(test: &mut TestApp, at: Pos2, points: f32) -> Drawn {
        let wheel = Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -points), modifiers: Default::default() };
        test.frame(vec![Event::PointerMoved(at)]);
        test.frame(vec![wheel]);
        for _ in 0..60 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    /// A list of 100 songs with the menu of song 4 open, and a place in the list beside the menu.
    fn with_song_menu(rows: &str) -> (TestApp, Pos2) {
        let mut test = themed(&ROWS_WITH_COVERS.replace("covers", rows));
        test.open_songs(100);
        test.frame(vec![]);
        let title = only(&test.frame(vec![]), "Song 4").center();
        assert!(test.press(title, PointerButton::Secondary).contains("Add to queue"));
        (test, title - vec2(20.0, 20.0))
    }

    #[test]
    fn a_song_menu_keeps_its_song_while_the_list_moves() {
        for rows in ["covers", "text"] {
            for points in [60.0, 300.0, 700.0, 3000.0] {
                let (mut test, beside) = with_song_menu(rows);
                let menu = scroll(&mut test, beside, points);
                let entry = menu.containing("Add to queue").first().unwrap_or_else(|| panic!("no menu, {rows}, down by {points}")).center();
                test.click(entry);
                let queue: Vec<u64> = test.app.queue.iter().map(|track| track.id).collect();
                assert_eq!(queue, [1, 2, 3, 4, 4], "{rows}, down by {points}");
            }
        }
    }

    #[test]
    fn a_song_menu_never_goes_over_to_another_song() {
        for rows in ["covers", "text"] {
            let (mut test, _) = with_song_menu(rows);
            test.songs().insert(0, song(200));
            test.frame(vec![]);
            let entry = test.frame(vec![]).containing("Add to queue")[0].center();
            test.click(entry);
            let queue: Vec<u64> = test.app.queue.iter().map(|track| track.id).collect();
            assert_eq!(queue, [1, 2, 3, 4, 4], "{rows}: the menu is the one of song 4, wherever that is");

            let (mut test, _) = with_song_menu(rows);
            let gone = test.songs().remove(3);
            test.frame(vec![]);
            assert!(!test.frame(vec![]).contains("Add to queue"), "{rows}: song 5 is in the place of song 4");
            test.songs().insert(3, gone);
            test.frame(vec![]);
            assert!(!test.frame(vec![]).contains("Add to queue"), "{rows}: it opened again by itself");
        }
    }

    #[test]
    fn a_playlist_menu_never_goes_over_to_another_playlist() {
        let show_albums = |test: &mut TestApp, ids: &[u64]| {
            let albums = ids.iter().filter_map(|id| crate::app::album_of(&song(*id))).collect();
            test.app.view = Page::Artist;
            test.app.current_artist = Some(7);
            test.app.artist_pages.insert(7, ArtistPage { albums, done: true, ..Default::default() }, 1);
            test.frame(vec![]);
        };
        let new = |test: &mut TestApp| {
            let new = Playlist { uuid: "New".into(), title: "New".into(), ..Default::default() };
            test.app.playlists.insert(0, new);
        };
        let new_album = |test: &mut TestApp| show_albums(test, &[9, 1, 2, 3]);
        let mut artist = glass();
        show_albums(&mut artist, &[1, 2, 3]);
        type Change<'a> = &'a dyn Fn(&mut TestApp);
        let cases: [(&str, TestApp, &str, Change); 3] =
            [("library", glass(), "Evening", &new), ("text nav", flood(WINDOW), "Evening", &new), ("cards", artist, "Album 2", &new_album)];
        for (name, mut test, title, change) in cases {
            test.frame(vec![]);
            let title = test.frame(vec![]).texts(title)[0];
            // The closed library shows only the covers of its rows.
            let at = if name == "library" { pos2(place(&test, "nav").center().x, title.center().y) } else { title.center() };
            assert!(test.press(at, PointerButton::Secondary).contains("Add to queue"), "{name}");
            assert!(test.frame(vec![]).contains("Add to queue"), "{name}: the menu stays while nothing changes");
            change(&mut test);
            test.frame(vec![]);
            assert!(!test.frame(vec![]).contains("Add to queue"), "{name}: the menu went over to the neighbour");
        }
    }

    #[test]
    fn the_menu_of_an_album_below_songs_stays_while_the_page_moves() {
        let mut test = themed(ROWS_WITH_COVERS);
        test.app.view = Page::Artist;
        test.app.current_artist = Some(7);
        test.app.artist_all_tracks = true;
        let albums = (1..=3).filter_map(|id| crate::app::album_of(&song(id))).collect();
        let page = ArtistPage { top_tracks: (11..=50).map(song).collect(), albums, done: true, ..Default::default() };
        test.app.artist_pages.insert(7, page, 1);
        let page = scroll(&mut test, pos2(700.0, 400.0), 9000.0);
        let album = only(&page, "Album 2").center();
        assert!(test.press(album, PointerButton::Secondary).contains("Add to queue"));
        assert!(scroll(&mut test, album - vec2(20.0, 20.0), -100.0).contains("Add to queue"));
    }

    #[test]
    fn the_first_covers_of_a_page_are_loaded_before_it_can_be_seen() {
        for rows in ["covers", "text"] {
            let asked = |set: fn(&mut TestApp)| {
                let mut test = themed(&ROWS_WITH_COVERS.replace("covers", rows));
                test.app.now_open = true;
                set(&mut test);
                covers_asked(&mut test);
                test.frame(vec![]);
                covers_asked(&mut test)
            };
            let list = asked(|test| test.open_songs(100));
            assert_eq!(list, covers_of(1..=60), "a list, {rows}");
            let artist = asked(|test| {
                test.app.view = Page::Artist;
                test.app.current_artist = Some(7);
                let page = ArtistPage { top_tracks: (1..=40).map(song).collect(), done: true, ..Default::default() };
                test.app.artist_pages.insert(7, page, 1);
            });
            assert_eq!(artist, covers_of(1..=10), "an artist, {rows}");
        }
    }

    #[test]
    fn rows_with_covers_are_lower_on_every_page() {
        let rows = |main: &str, set: fn(&mut TestApp)| {
            let mut test = themed(main);
            set(&mut test);
            test.frame(vec![]);
            let drawn = test.frame(vec![]);
            let covers: Vec<f32> = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(shape) if [36.0, 40.0].contains(&shape.rect.width()) && shape.rect.is_finite() && shape.rect.width() == shape.rect.height() => Some(shape.rect.width()),
                _ => None,
            }).collect();
            let artists = [3, 4].map(|id| only(&drawn, &format!("Artist {id}")));
            let title = only(&drawn, "Song 3");
            assert_eq!(title.bottom() <= artists[0].top() + 2.0, main.contains("text"), "{title:?} {artists:?}");
            ((artists[1].top() - artists[0].top()).round(), covers.first().copied())
        };
        type Open = (&'static str, fn(&mut TestApp));
        let pages: [Open; 3] = [
            ("playlist", |test| test.open_songs(4)),
            ("search", |test| {
                test.app.view = Page::Search;
                test.app.search_query = "neon".into();
                test.app.last_query = "neon".into();
                test.app.results = Some(SearchResults { tracks: (1..=4).map(song).collect(), ..Default::default() });
            }),
            ("artist", |test| {
                test.app.view = Page::Artist;
                test.app.current_artist = Some(7);
                let page = ArtistPage { top_tracks: (1..=4).map(song).collect(), done: true, ..Default::default() };
                test.app.artist_pages.insert(7, page, 1);
            }),
        ];
        for (page, set) in pages {
            assert_eq!(rows(ROWS_WITH_COVERS, set), (46.0, Some(36.0)), "{page}");
            // 7 points are free between two of these.
            assert_eq!(rows(&ROWS_WITH_COVERS.replace("covers", "text"), set), (54.0 + 7.0, Some(40.0)), "{page}");
        }
    }

    #[test]
    fn the_queue_looks_the_same_beside_rows_with_covers() {
        let queue = |main: &str| {
            let mut test = themed(main);
            test.app.queue_open = true;
            test.frame(vec![]);
            let drawn = test.frame(vec![]);
            ["Song 3", "Artist 3", "Song 4", "Artist 4"].map(|text| only(&drawn, text))
        };
        assert_eq!(queue(ROWS_WITH_COVERS), queue(&ROWS_WITH_COVERS.replace("covers", "text")));
    }

    #[test]
    fn a_row_with_a_cover_can_do_what_a_text_row_can() {
        let shown = |set: &dyn Fn(&mut TestApp)| {
            let mut test = themed(ROWS_WITH_COVERS);
            test.open_songs(4);
            set(&mut test);
            test.frame(vec![]);
            let drawn = test.frame(vec![]);
            (test, drawn)
        };
        let (mut test, drawn) = shown(&|_| {});
        test.click(only(&drawn, "Artist 4").center());
        assert!(test.app.view == Page::Artist, "the artist is a link");

        let (mut test, drawn) = shown(&|_| {});
        let row = only(&drawn, "Song 4").center();
        assert!(test.press(row, PointerButton::Secondary).contains("Add to queue"));

        let (mut test, drawn) = shown(&|_| {});
        let row = only(&drawn, "Song 4").center();
        test.click(row);
        assert_eq!(test.app.current.as_ref().map(|track| track.id), Some(4));

        let (mut test, drawn) = shown(&|test| test.app.liked_ids.extend([4]));
        let heart = pos2(WINDOW.x - 44.0 - 92.0, only(&drawn, "Song 4").bottom());
        let hearts = drawn.texts(crate::ui::icons::HEART);
        let heart = hearts.iter().min_by(|a, b| a.center().distance(heart).total_cmp(&b.center().distance(heart))).unwrap().center();
        test.click(heart);
        assert!(!test.app.liked_ids.contains(&4), "the heart at {heart:?}");
    }

    #[test]
    fn the_toast_stays_clear_of_the_controls() {
        let toast = |mut test: TestApp| {
            test.app.toast = Some(("Hello".into(), Instant::now() - Duration::from_secs(1)));
            test.frame(vec![]);
            only(&test.frame(vec![]), "Hello").center().y
        };
        // 124 points above the edge, and half of its own height
        let above_the_bar = toast(glass());
        assert!((750.0..776.0).contains(&above_the_bar), "{above_the_bar}");
        const CONTROLS_ON_TOP: &str = "rows = [\"88\", \"1fr\"]\ncolumns = [\"1fr\", \"44\"]\nlayout = \"\"\"\ncontrols settings\ncontent content\n\"\"\"";
        let at_the_edge = toast(themed(CONTROLS_ON_TOP));
        assert!((838.0..864.0).contains(&at_the_edge), "{at_the_edge}");
        let without_gaps = toast(themed(&format!("{CONTROLS_ON_TOP}\n[shape]\ngap = 0")));
        assert!((850.0..870.0).contains(&without_gaps), "{without_gaps}");
    }

    #[test]
    fn the_offline_note_lies_beside_the_settings_button() {
        const NOTE: &str = "Offline · downloads play";
        let mut test = glass();
        test.app.offline = true;
        test.frame(vec![]);
        let note = only(&test.frame(vec![]), NOTE);
        assert!((note.center().y - 34.0).abs() < 1.5 && note.right() < 1370.0 && note.right() > 1350.0, "{note:?}");

        let mut test = themed(BUTTON_BELOW);
        test.app.offline = true;
        test.frame(vec![]);
        let button = test.app.rects.settings.unwrap();
        let note = only(&test.frame(vec![]), NOTE);
        assert!((note.center().y - button.center().y).abs() < 1.5 && note.left() > button.right(), "{note:?}");
    }

}
