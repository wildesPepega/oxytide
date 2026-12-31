//! What the drawing on the screen has no room for, and the "…" menu that has it instead.

use eframe::egui::menu::{BarState, MenuRoot};
use eframe::egui::{self, pos2, vec2, Button as Entry, Event, Key, PointerButton, RawInput, Rect, RichText, Ui, UiBuilder, Vec2};

use super::header::top_tile;
use super::player::{gap, side};
use super::queue_level::has_room_for_row;
use super::{beside, content_rect, detail, family, points, text_nav, Drawer, Want};
use crate::app::{track_menu, App, TrackCtx};
use crate::config::RepeatMode;
use crate::theme::layout::{arrange, inside, Cell, Drawing, Placed, Size, What};
use crate::theme::parts::{Button, Click, ControlsStyle, Element, GroupStyle, LyricsStyle, NavPart, NavStyle, Options, Piece, TabsStyle};
use crate::theme::read::has;
use crate::theme::reader::Word;
use crate::theme::{look, popup_look, with_look};
use crate::ui::{self, icons, pointer_on_hover, Icon};

/// Less than this of a button cannot be used: its icon would be cut off.
const LEAST: Vec2 = Vec2::splat(ui::ICON_BUTTON);
/// The same for a place to click on.
const LEAST_PLACE: Vec2 = Vec2::splat(16.0);
const LEAST_QUEUE: Vec2 = Vec2::splat(120.0);
/// The covers, down to the first playlist.
const LEAST_NAV: Vec2 = vec2(40.0, 160.0);
const LEAST_SEARCH: Vec2 = vec2(100.0, LEAST.y);
/// With this share of their width the tabs can still be told apart.
const LEAST_TABS: f32 = 0.75;
/// The shortest slider of the volume.
pub const LEAST_SLIDER: f32 = 50.0;
/// Tracks add up to a hair less than asked for.
const HAIR: f32 = 0.5;
const TILE_GAP: f32 = 8.0;
const GROW: &str = "Full-screen player";

/// What has to be somewhere else as long as the drawings for this window stay like this. Search, queue and
/// library belong to the main view, also while the detail view is open.
#[derive(Default)]
pub struct Missing {
    /// No field, so the search page has one.
    pub search: bool,
    /// And nothing in the main view leads to that page.
    pub search_entry: bool,
    pub queue: bool,
    /// In the detail view.
    pub queue_in_detail: bool,
    /// The detail view has room for the queue level, which then takes its place.
    pub queue_has_level: bool,
    /// Home or the playlists.
    pub nav: bool,
    /// Only if a drawing of the main view has the entry for their wall.
    pub mixes: bool,
    /// Neither a word nor a library with covers leads to them, or the menu has the playlists anyway.
    pub artists: bool,
    /// The main view may have them, but a detail view that has neither them nor the settings covers it.
    pub is_home_covered: bool,
    pub is_search_covered: bool,
    /// In the view that is shown.
    pub settings: bool,
    /// They are missing, and `nav` has them.
    pub settings_in_nav: bool,
    pub close: bool,
    /// Lyrics or credits, in the detail view.
    text: bool,
    /// Something that opens the detail view.
    detail: bool,
    /// The song's menu.
    song: bool,
    /// Nothing in the view that is shown opens the settings menu.
    settings_menu: bool,
    buttons: Vec<Button>,
}

impl Missing {
    fn needs_menu(&self) -> bool {
        self.text || self.detail || self.song || self.settings_menu || !self.buttons.is_empty()
    }

    /// What does not depend on which of the two is shown. With `levels`, the last one can.
    #[cfg(test)]
    pub fn of_the_views(&self) -> [bool; 6] {
        [self.search, self.search_entry, self.queue, self.queue_in_detail, self.nav, self.text]
    }
}

/// Which of the `controls` have what the drawing leaves out in their "…" menu.
#[derive(Clone, Default, PartialEq)]
pub enum Extras {
    #[default]
    None,
    In(String),
    /// No `controls` have room for it.
    Homeless,
}

impl Extras {
    fn are_in(&self, name: &str) -> bool {
        match self {
            Extras::In(carrier) => carrier == name,
            Extras::None | Extras::Homeless => false,
        }
    }
}

/// What a "…" menu remembers from one frame to the next.
#[derive(Clone, Default)]
struct Menu {
    bar: BarState,
    size: Vec2,
    pass: u64,
}

impl Menu {
    /// Closed if its button was not there in between.
    fn load(ctx: &egui::Context, id: egui::Id) -> Self {
        let menu: Self = ctx.data(|data| data.get_temp(id)).unwrap_or_default();
        if menu.pass + 1 < ctx.cumulative_pass_nr() { Self { size: menu.size, ..Self::default() } } else { menu }
    }
}

/// The buttons of `controls` in the room that there is.
pub struct ButtonRow {
    pub shown: Vec<Button>,
    hidden: Vec<Button>,
    pub has_menu: bool,
    pub style: ControlsStyle,
}

impl ButtonRow {
    fn lacks_room_with_detail(&self) -> bool {
        !self.hidden.is_empty() && self.shown.iter().chain(&self.hidden).any(|button| *button == Button::Detail)
    }

    /// The room before "…".
    pub fn menu_gap(&self) -> f32 {
        self.shown.last().map_or(0.0, |last| gap(self.style, *last, Button::Queue))
    }
}

impl App {
    /// Whether the view that is open, or that opens, cannot show the queue.
    pub(in crate::app) fn queue_is_in_drawer(&self) -> bool {
        let missing = &self.rects.missing;
        if self.shows_detail() { missing.queue_in_detail } else { missing.queue }
    }

    pub(super) fn button_row(&self, ui: &Ui, name: &str, buttons: &[Button], style: ControlsStyle, room: f32) -> ButtonRow {
        let has_extras = self.rects.extras.are_in(name);
        let fits = |row: &ButtonRow| {
            let slider = if row.shown.contains(&Button::Volume) { LEAST_SLIDER } else { 0.0 };
            self.row_width(ui, row) + slider <= room + HAIR
        };
        let mut row = ButtonRow { shown: buttons.to_vec(), hidden: Vec::new(), has_menu: has_extras, style };
        if self.rects.area_opens_detail && !fits(&row) {
            let (hidden, shown) = buttons.iter().partition(|button| **button == Button::Detail);
            let others = ButtonRow { shown, hidden, has_menu: has_extras, style };
            if fits(&others) {
                return others;
            }
        }
        while !fits(&row) {
            let Some(last) = row.shown.iter().rposition(|button| *button != Button::Play) else {
                row.has_menu = false;
                break;
            };
            row.has_menu = true;
            row.hidden.insert(0, row.shown.remove(last));
        }
        row
    }

    /// Draws as many elements as it takes to find `controls` with room for what is left out.
    pub(super) fn arrange_with_menu<'d>(&mut self, ui: &Ui, drawing: &'d Drawing) -> Vec<Placed<'d>> {
        self.rects.extras = Extras::None;
        self.rects.area_opens_detail = false;
        let mut placed = self.arranged(ui, drawing);
        let lacks_room = self.rows(ui, &placed).any(|(_, row)| row.lacks_room_with_detail());
        self.rects.area_opens_detail = !self.draws_detail() && opens_detail(drawing, &placed, None);
        if self.rects.area_opens_detail && lacks_room {
            placed = self.arranged(ui, drawing);
        }
        // the menu does not change it
        let mut queue_has_level = None;
        self.rects.missing = self.find_missing(ui, drawing, &placed, &mut queue_has_level);
        if !self.rects.missing.needs_menu() {
            return placed;
        }
        let mut carriers = Vec::new();
        collect_controls(drawing, &mut carriers);
        let have_menu: Vec<&str> = self.rows(ui, &placed).filter(|(_, row)| row.has_menu).map(|(name, _)| name).collect();
        carriers.sort_by_key(|(name, piece)| (!have_menu.contains(name), !piece.has_play()));
        // A file can have 64 of them, and each one lays out the whole view again.
        for (name, _) in carriers.into_iter().take(8) {
            self.rects.extras = Extras::In(name.to_owned());
            let placed = self.arranged(ui, drawing);
            if self.rows(ui, &placed).any(|(of, row)| of == name && row.has_menu) {
                self.rects.missing = self.find_missing(ui, drawing, &placed, &mut queue_has_level);
                return placed;
            }
        }
        self.rects.extras = Extras::Homeless;
        placed
    }

    /// All `controls` that are high enough to be used.
    fn rows<'a>(&'a self, ui: &'a Ui, placed: &'a [Placed]) -> impl Iterator<Item = (&'a str, ButtonRow)> {
        let window = ui.ctx().screen_rect().size();
        placed.iter().filter_map(move |Placed { cell, rect }| {
            let What::Piece(Piece { options: Options::Controls { buttons, style: look }, style, .. }) = &cell.what else { return None };
            let room = inside(*rect, &style.padding, window).size();
            (room.y >= LEAST.y).then(|| (cell.name.as_str(), self.button_row(ui, &cell.name, buttons, *look, room.x)))
        })
    }

    /// `queue_has_level`: the answer from before in this frame.
    fn find_missing(&mut self, ui: &Ui, drawing: &Drawing, placed: &[Placed], queue_has_level: &mut Option<bool>) -> Missing {
        let window = ui.ctx().screen_rect().size();
        let in_detail = self.draws_detail();
        let design = self.design.clone();
        let [main, detail_view] = [&design.main, &design.detail].map(|view| view.drawing(ui.max_rect().width()));
        let shrunk = self.main_shrunk(main, window);
        let main = shrunk.as_ref().unwrap_or(main);
        let mut outline = self.outline(ui, if in_detail { main } else { detail_view });
        let made = if in_detail { self.with_room_for_page(ui, main, &outline, false) } else { None };
        if let Some(made) = &made {
            outline = self.outline(ui, made);
        }
        let (in_main, in_detail_view) = if in_detail { (&outline[..], placed) } else { (placed, &outline[..]) };
        let has_room = |placed: &[Placed], least: Vec2, test: &dyn Fn(&Piece) -> bool| with_room(placed, window, least, test).is_some();
        let element = |element: Element| move |piece: &Piece| piece.element == element;

        // What the main view has is there as soon as the detail view is closed.
        let mut queue = has_room(in_main, LEAST_QUEUE, &element(Element::Queue));
        if !queue && !self.queue_open && has(main, &element(Element::Queue)) {
            self.queue_open = true;
            let mut opened = if in_detail { self.outline(ui, main) } else { self.arranged(ui, main) };
            let made = self.with_room_for_page(ui, main, &opened, !in_detail);
            if let Some(made) = &made {
                opened = if in_detail { self.outline(ui, made) } else { self.arranged(ui, made) };
            }
            queue = has_room(&opened, LEAST_QUEUE, &element(Element::Queue));
            self.queue_open = false;
        }
        let mut in_detail_too = has_room(in_detail_view, LEAST_QUEUE, &element(Element::Queue));
        if !in_detail_too && !self.queue_open && has(detail_view, &element(Element::Queue)) {
            self.queue_open = true;
            let opened = if in_detail { self.arranged(ui, detail_view) } else { self.outline(ui, detail_view) };
            in_detail_too = has_room(&opened, LEAST_QUEUE, &element(Element::Queue));
            self.queue_open = false;
        }
        // from the outline in both views, or the answer could change while one gives way to the other
        let names_row = || [Element::Relief, Element::Timeline].iter().all(|own| has(detail_view, &element(*own)));
        let queue_has_level = !queue
            && *queue_has_level.get_or_insert_with(|| {
                names_row() && {
                    let own = in_detail.then(|| self.outline(ui, detail_view));
                    has_room_for_row(own.as_deref().unwrap_or(in_detail_view), window)
                }
            });
        let covers = has_room(in_main, LEAST_NAV, &|piece| matches!(piece.options, Options::Nav { style: NavStyle::Covers, .. }));
        let words_have = |part: NavPart| {
            in_main.iter().any(|Placed { cell, rect }| match &cell.what {
                What::Piece(Piece { options: Options::Nav { style: NavStyle::Text, show }, style, .. }) => {
                    text_nav::room_for(show, part).is_some_and(|least| is_enough(inside(*rect, &style.padding, window).size(), least))
                }
                _ => false,
            })
        };
        let nav_has = |part: NavPart| covers || words_have(part);
        let settings = has_room(placed, LEAST, &element(Element::Settings));
        let settings_in_nav = !settings && nav_has(NavPart::Settings);
        let settings_menu = !settings && (in_detail || !settings_in_nav);
        let is_covered = |own: Element| in_detail && settings_menu && !has_room(placed, LEAST, &element(own));
        let mut main_drawings = design.main.narrow.iter().map(|(_, narrow)| narrow).chain([&design.main.wide]);
        let offers_mixes = main_drawings.any(|drawing| has(drawing, &|piece| piece.leads_to(NavPart::Mixes)));
        let nav = !(nav_has(NavPart::Home) && nav_has(NavPart::Playlists));
        let is_home_covered = is_covered(Element::Home);

        let tabs = self.tabs_size(ui) * vec2(LEAST_TABS, 0.5);
        let tabs = |style: TabsStyle| has_room(in_detail_view, tabs, &|piece| piece.options == Options::Tabs(style));
        let column = has_room(in_detail_view, LEAST_QUEUE, &|piece| piece.options == Options::Lyrics(LyricsStyle::Column));
        let text = tabs(TabsStyle::Drawer) || column && tabs(TabsStyle::Switch);
        // The main view does not change with what only one drawing of the detail view leaves out. Without `levels` it
        // does: themes from before there were any rely on it.
        let has_tabs = |drawing: &Drawing| has(drawing, &element(Element::Tabs));
        let mut every_width = design.detail.narrow.iter().map(|(_, narrow)| narrow).chain([&design.detail.wide]);
        let is_left_out = has(detail_view, &element(Element::Levels)) && !has_tabs(detail_view) && every_width.any(has_tabs);
        let text = text || !in_detail && is_left_out;
        // A menu that opens with the right button is easy to miss: only the usual title does without the entry.
        let song = super::titles(drawing).into_iter().find(|(title, _)| *title == "title").and_then(|(_, group)| group);
        let song = placed.iter().any(|Placed { cell, rect }| Some(cell.name.as_str()) == song && is_enough(rect.size(), LEAST_PLACE));
        let offered: Vec<Button> = self
            .rows(ui, placed)
            .flat_map(|(_, row)| if row.has_menu { [row.shown, row.hidden].concat() } else { row.shown })
            .collect();
        // The way into the detail view has an entry of its own.
        let buttons = Button::WORDS.iter().map(|(_, button)| *button).filter(|button| *button != Button::Detail);
        let detail = in_detail || offered.contains(&Button::Detail) || opens_detail(drawing, placed, None);
        let search = !has_room(in_main, LEAST_SEARCH, &element(Element::Search));
        Missing {
            search,
            search_entry: search && !words_have(NavPart::Search),
            queue: !queue,
            queue_in_detail: !in_detail_too,
            queue_has_level,
            nav,
            mixes: offers_mixes && (!words_have(NavPart::Mixes) || nav || is_home_covered),
            artists: !nav_has(NavPart::Artists) || nav || is_home_covered,
            is_home_covered,
            is_search_covered: is_covered(Element::Search),
            settings: !settings,
            settings_in_nav,
            close: in_detail && !has_room(placed, LEAST, &element(Element::Close)),
            text: !text,
            detail: !detail,
            song: !song,
            settings_menu,
            buttons: buttons.filter(|button| !offered.contains(button)).collect(),
        }
    }

    /// About where everything would be in a view that is not shown. Its texts are not laid out: egui would
    /// draw them into its font texture, and the first size of a font that it meets sets the line height of
    /// others.
    pub(super) fn outline<'d>(&mut self, ui: &Ui, drawing: &'d Drawing) -> Vec<Placed<'d>> {
        let area = ui.max_rect();
        self.estimating(|app| arrange(drawing, area, area.size(), &mut |cell, room| app.estimate(ui, cell, room)))
    }

    pub(super) fn estimating<R>(&mut self, look: impl FnOnce(&mut Self) -> R) -> R {
        // They are about another view.
        let of_view = (std::mem::take(&mut self.rects.extras), std::mem::take(&mut self.rects.area_opens_detail));
        let answer = look(self);
        (self.rects.extras, self.rects.area_opens_detail) = of_view;
        answer
    }

    pub(super) fn estimate(&mut self, ui: &Ui, cell: &Cell, room: Vec2) -> Vec2 {
        let What::Piece(piece) = &cell.what else { return Vec2::ZERO };
        let size = match (piece.element, &piece.options) {
            (Element::Tabs, _) => self.tabs_size(ui),
            (Element::Lyrics, Options::Lyrics(LyricsStyle::Line)) => {
                let line = self.sung_line().into_iter().collect();
                self.large_text.estimate(ui.ctx(), &family(piece.font()), points(piece), &[line])
            }
            (Element::Title | Element::Artist | Element::Time | Element::Status, _) => {
                let texts = self.widest_texts(piece);
                self.large_text.estimate(ui.ctx(), &family(piece.font()), points(piece), &texts)
            }
            _ => return self.measure(ui, &cell.name, piece, room),
        };
        let window = ui.ctx().screen_rect().size();
        let inner = inside(Rect::from_min_size(egui::Pos2::ZERO, room), &piece.style.padding, window).size();
        if size == Vec2::ZERO { size } else { size.min(inner) + room - inner }
    }

    /// `row` belongs to the `controls` with this name.
    pub(super) fn more_button(&mut self, ui: &mut Ui, name: &str, row: &ButtonRow) {
        // Of its own, or the menu would close when a button before it comes or goes.
        let id = ui.id().with("more");
        let (_, rect) = ui.allocate_space(Vec2::splat(side(row.style)));
        let button = ui.interact(rect, id, egui::Sense::click());
        let is_open = Menu::load(ui.ctx(), id).bar.is_some();
        match row.style {
            ControlsStyle::Round => ui::paint_icon_button(ui, &button, Icon::More, is_open),
            ControlsStyle::Plain => ui::paint_plain_button(ui, &button, Icon::More.glyph(), is_open),
        }
        let has_extras = self.rects.extras.are_in(name);
        self.more_menu(&button, &row.hidden, has_extras);
    }

    fn more_menu(&mut self, button: &egui::Response, hidden: &[Button], has_extras: bool) {
        let ctx = &button.ctx;
        pointer_on_hover(button);
        let Menu { mut bar, size, .. } = Menu::load(ctx, button.id);
        if bar.is_none() {
            button.clone().on_hover_text("More");
        }
        let screen = ctx.screen_rect();
        let (corner, align) = beside(button.rect, screen);
        let place = align.anchor_size(corner, size);
        if let Some(root) = bar.as_ref() {
            root.menu_state.write().rect = place;
        }
        // egui puts a menu below its button, and at the bottom of the window over it.
        let style = ctx.style();
        let below = pos2(place.left() + egui::Frame::menu(&style).total_margin().left, place.top() - style.spacing.menu_spacing);
        let mut anchor = button.clone();
        anchor.rect = Rect::from_min_size(below, Vec2::ZERO);
        let room = (screen.bottom() - button.rect.bottom()).max(button.rect.top() - screen.top());
        bar.bar_menu(&anchor, |ui| {
            with_look(popup_look(), || {
                ui.set_min_width((screen.width() - 32.0).clamp(0.0, 230.0));
                let height = (room - 32.0).max(140.0).min(screen.height() - 32.0).max(0.0);
                menu_scroll(height).show(ui, |ui| self.more_entries(ui, hidden, has_extras));
            });
        });
        self.rects.menu_open |= bar.is_some();
        let size = bar.as_ref().map_or(size, |root| root.menu_state.read().rect.size());
        let menu = Menu { bar, size, pass: ctx.cumulative_pass_nr() };
        ctx.data_mut(|data| data.insert_temp(button.id, menu));
    }

    pub(in crate::app) fn more_entries(&mut self, ui: &mut Ui, hidden: &[Button], has_extras: bool) {
        for button in hidden {
            self.button_entry(ui, *button);
        }
        if !has_extras {
            return;
        }
        for button in self.rects.missing.buttons.clone() {
            self.button_entry(ui, button);
        }
        let has_song = self.current.is_some();
        let Missing { text, detail, song, settings_menu, .. } = self.rects.missing;
        let [words, credits] = self.tab_labels(ui);
        let entries = [
            (text, icons::QUOTES, words, Want::Open(Drawer::Text)),
            (text, icons::IDENTIFICATION_CARD, credits, Want::Open(Drawer::Credits)),
            (detail, icons::ARROWS_OUT_SIMPLE, GROW, Want::Detail),
        ];
        for (_, icon, label, want) in entries.into_iter().filter(|(is_missing, ..)| *is_missing) {
            if entry(ui, has_song, icon, label) {
                self.wants.push(want);
            }
        }
        if song {
            self.song_entry(ui);
        }
        if settings_menu && entry(ui, true, icons::GEAR, "Settings") {
            self.wants.push(Want::Settings);
        }
    }

    fn button_entry(&mut self, ui: &mut Ui, button: Button) {
        let (icon, label, want) = match button {
            Button::Volume => {
                ui.horizontal(|ui| {
                    ui.add_space(ui.spacing().button_padding.x);
                    self.mute_button(ui);
                    ui.add_space(4.0);
                    self.volume_slider(ui, 120.0, false);
                });
                return;
            }
            Button::Repeat => {
                // The next click goes on to the next kind, so the menu stays.
                let repeat = self.repeat_mode();
                let icon = if repeat == RepeatMode::One { icons::REPEAT_ONCE } else { icons::REPEAT };
                if ui.button(format!("{icon}  {}", super::player::repeat_tip(repeat))).clicked() {
                    self.wants.push(Want::Repeat);
                }
                return;
            }
            Button::Like => {
                let liked = self.plays_liked();
                let label = if liked { "Remove from Liked Songs" } else { "Add to Liked Songs" };
                let id = self.current.as_ref().map(|track| track.id);
                if entry(ui, id.is_some(), icons::HEART, label) {
                    self.wants.extend(id.map(|id| Want::Like(id, !liked)));
                }
                return;
            }
            Button::Shuffle => (icons::SHUFFLE, super::player::shuffle_tip(self.shuffle_on()), Want::Shuffle),
            Button::Previous => (icons::SKIP_BACK, "Previous", Want::Previous),
            Button::Next => (icons::SKIP_FORWARD, "Next", Want::Next),
            Button::Queue => {
                let resp = entry_response(ui, true, icons::QUEUE, "Queue");
                if resp.clicked() {
                    self.wants.push(self.queue_want(&resp));
                }
                return;
            }
            Button::Play => (icons::PLAY, "Play / Pause", Want::Play),
            Button::Detail => {
                let (icon, label) = if self.draws_detail() { (icons::ARROWS_IN_SIMPLE, "Minimize") } else { (icons::ARROWS_OUT_SIMPLE, GROW) };
                if entry(ui, self.current.is_some(), icon, label) {
                    self.wants.push(Want::Detail);
                }
                return;
            }
        };
        if entry(ui, true, icon, label) {
            self.wants.push(want);
        }
    }

    fn song_entry(&mut self, ui: &mut Ui) {
        let label = format!("{}  Song", icons::MUSIC_NOTE);
        let Some(track) = &self.current else {
            ui.add_enabled(false, Entry::new(label));
            return;
        };
        let list = self.list_in_menu();
        let ctx = TrackCtx { is_picked: None, playing_list: list.as_deref(), liked: &self.liked_ids, playlists: &self.playlists, playing: self.playing, bars: self.viz, downloads: &self.downloads, offline: self.offline, lrclib_off: self.cfg.songs_without_lrclib(), lrclib_shown: self.song_of_lrclib(), remove_at: None, can_move: false, last: 0, drags: false, list: None, in_queue: None, nth: None, next: None, notes: None, rows: self.rows };
        let liked = self.liked_ids.contains(&track.id);
        let mut action = None;
        ui.menu_button(label, |ui| track_menu(ui, track, liked, &ctx, &mut action));
        self.wants.extend(action.map(|chosen| Want::Track(Box::new(chosen))));
    }

    pub(in crate::app) fn close_context_menu(ctx: &egui::Context) {
        BarState::default().store(ctx, egui::Id::new(CONTEXT_MENU));
    }

    /// A left press beside a context menu only closes it: egui would also give the click to what lies there. The wheel
    /// does not move the covers below the menu of the queue either.
    pub(in crate::app) fn shield_menu(&mut self, ctx: &egui::Context, input: &mut RawInput) {
        let bar = BarState::load(ctx, egui::Id::new(CONTEXT_MENU));
        let mut root = bar.as_ref().filter(|_| shows_context_menu(ctx));
        let holds_row = self.queue_menu_holds_row(ctx);
        let mut pointer = ctx.pointer_latest_pos();
        input.events.retain(|event| match event {
            Event::PointerMoved(at) => {
                pointer = Some(*at);
                true
            }
            // egui closes the menu itself, and what comes after is not about it any more
            Event::Key { key: Key::Escape, pressed: true, .. } => {
                root = None;
                true
            }
            Event::PointerButton { pos, button, pressed: true, .. } => {
                let mut is_closed = root.take_if(|root| !root.menu_state.read().area_contains(*pos)).is_some();
                if is_closed {
                    Self::close_context_menu(ctx);
                }
                is_closed |= self.leaves_sleep_list(ctx, *pos);
                if *button != PointerButton::Primary {
                    return true;
                }
                self.is_press_spent = is_closed;
                !is_closed
            }
            Event::PointerButton { button: PointerButton::Primary, pressed: false, .. } => !std::mem::take(&mut self.is_press_spent),
            Event::MouseWheel { .. } if holds_row => root.is_none_or(|root| pointer.is_some_and(|at| root.menu_state.read().area_contains(at))),
            _ => true,
        });
    }

    /// Whether the settings menu has the entries that no `controls` have room for.
    pub(in crate::app) fn extras_in_settings(&self) -> bool {
        self.rects.extras == Extras::Homeless && !self.rects.missing.settings
    }

    /// Where the app puts buttons into the corner of a view itself, and with which icons.
    pub(super) fn corner_places(&self, ui: &Ui, placed: &[Placed]) -> Vec<(Rect, &'static str)> {
        let more = self.rects.extras == Extras::Homeless && self.rects.missing.settings;
        let tiles = [(self.rects.missing.close, icons::ARROWS_IN_SIMPLE), (more, icons::DOTS_THREE)];
        if tiles.iter().all(|(is_there, _)| !is_there) {
            return Vec::new();
        }
        let mut taken = self.controls_on_screen(ui, placed);
        let icons = tiles.into_iter().filter_map(|(is_there, icon)| is_there.then_some(icon));
        icons.map(|icon| {
            let tile = free_corner(ui.max_rect(), &taken);
            taken.push(tile);
            (tile, icon)
        }).collect()
    }

    pub(super) fn corner_tiles(&mut self, ui: &mut Ui, places: &[(Rect, &'static str)]) {
        for &(tile, icon) in places {
            with_look(popup_look(), || {
                let mut ui = ui.new_child(UiBuilder::new().id_salt(("corner", icon)).max_rect(tile));
                ui::use_look(&mut ui);
                let l = look();
                ui.painter().rect_filled(tile, l.round(14.0), l.panel_solid);
                let resp = ui.interact(tile, ui.id().with("button"), egui::Sense::click());
                pointer_on_hover(&resp);
                top_tile(&ui, tile, resp.hovered(), false, icon, 18.0, l.text, egui::FontFamily::Proportional);
                if icon == icons::DOTS_THREE {
                    self.more_menu(&resp, &[], true);
                } else if resp.on_hover_text("Minimize (Esc)").clicked() {
                    self.now_open = !self.now_open;
                }
            });
        }
    }

    /// Where something can be clicked that a button of the app must not cover.
    fn controls_on_screen(&self, ui: &Ui, placed: &[Placed]) -> Vec<Rect> {
        let window = ui.ctx().screen_rect().size();
        let area = |Placed { cell, rect }: &Placed| match &cell.what {
            What::Piece(piece) if !matches!(piece.element, Element::Content | Element::Lyrics | Element::Cover | Element::Relief | Element::Status | Element::Time) => {
                let size = self.measure(ui, &cell.name, &self.sized(&cell.name, piece), rect.size());
                (size != Vec2::ZERO).then(|| content_rect(*rect, size, piece, window))
            }
            _ => None,
        };
        placed.iter().filter_map(area).filter(|rect| rect.is_positive()).collect()
    }
}

/// Where egui keeps the one context menu that can be open.
pub(super) const CONTEXT_MENU: &str = "__egui::context_menu";

/// `Context::is_context_menu_open` stays true if what the menu belongs to is gone.
pub fn shows_context_menu(ctx: &egui::Context) -> bool {
    let bar = BarState::load(ctx, egui::Id::new(CONTEXT_MENU));
    let layer = |menu: &MenuRoot| egui::LayerId::new(egui::Order::Foreground, menu.id.with("__menu"));
    bar.as_ref().is_some_and(|menu| ctx.memory(|memory| memory.areas().visible_last_frame(&layer(menu))))
}

pub fn menu_scroll(height: f32) -> egui::ScrollArea {
    // Without the least height, egui stops at the 400 points that it gives a new area.
    egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height)
}

/// An entry of the menu. The answer is whether it was clicked, and then the menu closes.
fn entry(ui: &mut Ui, enabled: bool, icon: &str, label: &str) -> bool {
    entry_response(ui, enabled, icon, label).clicked()
}

fn entry_response(ui: &mut Ui, enabled: bool, icon: &str, label: &str) -> egui::Response {
    let resp = ui.add_enabled(enabled, Entry::new(RichText::new(format!("{icon}  {label}"))));
    if resp.clicked() {
        ui.close_menu();
    }
    resp
}

/// The first element that passes the `test` and has at least this much room.
pub(super) fn with_room<'a, 'd>(placed: &'a [Placed<'d>], window: Vec2, least: Vec2, test: &dyn Fn(&Piece) -> bool) -> Option<&'a Placed<'d>> {
    placed.iter().find(|Placed { cell, rect }| match &cell.what {
        What::Piece(piece) => test(piece) && is_enough(inside(*rect, &piece.style.padding, window).size(), least),
        What::Group(..) => false,
    })
}

/// The name of the first search field that can be used.
pub fn usable_search<'d>(placed: &[Placed<'d>], window: Vec2) -> Option<&'d str> {
    with_room(placed, window, LEAST_SEARCH, &|piece| piece.element == Element::Search).map(|field| field.cell.name.as_str())
}

fn is_enough(size: Vec2, least: Vec2) -> bool {
    size.x + HAIR >= least.x && size.y + HAIR >= least.y
}

fn collect_controls<'d>(drawing: &'d Drawing, found: &mut Vec<(&'d str, &'d Piece)>) {
    for cell in &drawing.cells {
        match &cell.what {
            What::Group(inner, _) => collect_controls(inner, found),
            What::Piece(piece) if piece.element == Element::Controls => found.push((&cell.name, piece)),
            What::Piece(_) => {}
        }
    }
}

/// Whether there is a place that opens the detail view with every song. Around a title that is as wide as its
/// text, there is only the link to the album.
fn opens_detail(drawing: &Drawing, placed: &[Placed], around: Option<Click>) -> bool {
    drawing.cells.iter().any(|cell| match &cell.what {
        What::Group(inner, GroupStyle(style)) => opens_detail(inner, placed, style.click.or(around)),
        What::Piece(piece) => {
            let is_measured = drawing.columns[cell.columns.clone()].iter().all(|size| matches!(size, Size::Auto | Size::AutoOf(_)));
            let is_free = match piece.element {
                Element::Cover => true,
                Element::Title | Element::Artist | Element::Time | Element::Status | Element::Lyrics => !is_measured,
                _ => false,
            };
            let room = super::place_of(placed, cell).map_or(Vec2::ZERO, |rect| rect.size());
            is_free && piece.style.click.or(around) == Some(Click::Detail) && is_enough(room, LEAST_PLACE)
        }
    })
}

/// As far up and right as there is room beside what is `taken`, or else right in the corner.
fn free_corner(area: Rect, taken: &[Rect]) -> Rect {
    let size = detail::CLOSE.min(area.width()).min(area.height());
    let margin = 12.0_f32.min((area.width() - size) / 2.0).min((area.height() - size) / 2.0);
    let room = area.shrink(margin);
    let at = |right: f32, top: f32| Rect::from_min_size(pos2(right - size, top), Vec2::splat(size));
    let mut top = room.top();
    while top + size <= room.bottom() {
        let mut tile = at(room.right(), top);
        while tile.left() >= room.left() {
            let Some(other) = taken.iter().find(|other| other.intersects(tile)) else { return tile };
            tile = at(other.left() - TILE_GAP, top);
        }
        top += size + TILE_GAP;
    }
    at(room.right(), room.top())
}

#[cfg(test)]
mod tests {
    use eframe::egui::{pos2, Event, Id, Key, Modifiers, PointerButton, Pos2, Rect};

    use super::super::queue_level::tests::frames;
    use super::super::tests::{flood, glass, only, place, WINDOW};
    use super::super::wall::WallKind;
    use super::{icons, shows_context_menu, BarState, CONTEXT_MENU};
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::model::Playlist;
    use crate::theme::parts::Rows;
    use crate::theme::read::read;

    const BOARD: &str = include_str!("../../../examples/themes/board.toml");

    /// Where a right click opens a menu, and a place beside it with something else to click on.
    struct Scene {
        what: String,
        test: TestApp,
        menu: Pos2,
        beside: Pos2,
        /// What is open and what loads after a click beside the menu.
        wanted: (Option<String>, Option<u64>),
        /// The entry of a menu that does the same.
        entry: String,
    }

    fn lists(prefix: &str, name: &str) -> Vec<Playlist> {
        (1..=9).map(|n| Playlist { uuid: format!("{prefix}{n}"), title: format!("{name} {n}"), ..Default::default() }).collect()
    }

    /// `text`, if it lies in `area`.
    #[track_caller]
    fn within(drawn: &Drawn, area: Rect, text: &str) -> Pos2 {
        let all = drawn.texts(text);
        let found: Vec<Pos2> = all.iter().map(Rect::center).filter(|at| area.y_range().contains(at.y) && area.expand(200.0).contains(*at)).collect();
        assert_eq!(found.len(), 1, "\"{text}\" in {area:?}: {all:?}");
        found[0]
    }

    fn scenes() -> Vec<Scene> {
        let board = || {
            let mut test = TestApp::new(WINDOW);
            test.pick(read(BOARD).unwrap_or_else(|problem| panic!("{problem}")));
            test.wait_for_fonts();
            test
        };
        let themes: [(&str, &dyn Fn() -> TestApp); 3] = [("Glass", &glass), ("Flood", &|| flood(WINDOW)), ("Board", &board)];
        let play = format!("{}  Play", icons::PLAY);
        let open_it = format!("{}  Open", icons::FOLDER_OPEN);
        let mut scenes = Vec::new();
        for (theme, open) in themes {
            let mut test = open();
            // not the songs of the page
            (test.app.queue, test.app.queue_index, test.app.current) = (vec![song(21)], 0, Some(song(21)));
            test.open_songs(9);
            let drawn = frames(&mut test, 20);
            let [menu, beside] = ["Song 3", "Song 1"].map(|name| only(&drawn, name).center());
            scenes.push(Scene { what: format!("{theme}: songs"), test, menu, beside, wanted: (Some("Morning".into()), Some(1)), entry: play.clone() });

            let mut test = open();
            test.app.playlists = lists("p", "List");
            test.open_songs(9);
            let drawn = frames(&mut test, 20);
            let nav = place(&test, "nav");
            let [menu, beside] = ["List 5", "List 3"].map(|name| pos2(nav.center().x, within(&drawn, nav, name).y));
            scenes.push(Scene { what: format!("{theme}: library"), test, menu, beside, wanted: (Some("p3".into()), None), entry: open_it.clone() });

            let mut test = open();
            test.app.home = vec![("Popular".into(), lists("c", "Card"))];
            let drawn = frames(&mut test, 20);
            let [menu, beside] = ["Card 2", "Card 1"].map(|name| drawn.texts(name)[0].center());
            scenes.push(Scene { what: format!("{theme}: cards"), test, menu, beside, wanted: (Some("c1".into()), None), entry: open_it.clone() });

            if theme != "Glass" {
                let mut test = open();
                test.app.playlists = lists("p", "List");
                test.app.open_wall(WallKind::Playlists);
                let drawn = frames(&mut test, 20);
                let wall = place(&test, "wall");
                let [menu, beside] = ["List 3", "List 2"].map(|name| drawn.texts(name).iter().map(Rect::center).find(|at| wall.contains(*at)).unwrap());
                scenes.push(Scene { what: format!("{theme}: wall"), test, menu, beside, wanted: (Some("p2".into()), None), entry: open_it.clone() });
            }
        }
        scenes
    }

    fn menu_id(test: &TestApp) -> Option<Id> {
        let bar = BarState::load(&test.ctx, Id::new(CONTEXT_MENU));
        bar.as_ref().map(|root| root.id).filter(|_| shows_context_menu(&test.ctx))
    }

    fn click(test: &mut TestApp, at: Pos2, is_quick: bool) {
        if is_quick {
            test.frame(vec![Event::PointerMoved(at)]);
            test.frame(vec![button(at, true), button(at, false)]);
        } else {
            test.click(at);
        }
        frames(test, 3);
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
    }

    impl Scene {
        #[track_caller]
        fn open_menu(&mut self) {
            self.test.press(self.menu, PointerButton::Secondary);
            frames(&mut self.test, 3);
            assert!(menu_id(&self.test).is_some(), "{}", self.what);
            let bar = BarState::load(&self.test.ctx, Id::new(CONTEXT_MENU));
            assert!(!bar.as_ref().unwrap().menu_state.read().area_contains(self.beside), "{}: it is not beside the menu", self.what);
        }

        fn choose(&mut self, entry: &str) {
            let at = *frames(&mut self.test, 3).containing(entry).first().unwrap_or_else(|| panic!("{}: no {entry}", self.what));
            self.test.click(at.center());
        }

        fn state(&self) -> (Option<String>, Option<u64>) {
            let app = &self.test.app;
            assert!(app.pending.is_empty() && app.dialog.is_none(), "{}", self.what);
            (app.open_playlist.as_ref().map(|open| open.uuid.clone()), app.loading)
        }
    }

    #[test]
    fn a_click_beside_a_menu_only_closes_it() {
        let mut rows = Vec::new();
        for mut scene in scenes() {
            rows.push(scene.test.app.rows);
            let before = (scene.state(), scene.test.app.wall.is_open);
            for is_quick in [false, true] {
                scene.open_menu();
                click(&mut scene.test, scene.beside, is_quick);
                let what = format!("{}, quick: {is_quick}", scene.what);
                assert_eq!((menu_id(&scene.test), (scene.state(), scene.test.app.wall.is_open)), (None, before.clone()), "{what}");
            }
            click(&mut scene.test, scene.beside, false);
            assert_eq!(scene.state(), scene.wanted, "{}: the next click counts", scene.what);
        }
        assert!(rows.contains(&Rows::Text) && rows.contains(&Rows::Covers));
    }

    #[test]
    fn a_right_click_beside_a_menu_opens_the_other() {
        for mut scene in scenes() {
            let before = scene.state();
            scene.open_menu();
            let first = menu_id(&scene.test);
            scene.test.press(scene.beside, PointerButton::Secondary);
            frames(&mut scene.test, 3);
            let other = menu_id(&scene.test);
            assert!(other.is_some() && other != first && scene.state() == before, "{}", scene.what);
            let entry = scene.entry.clone();
            scene.choose(&entry);
            assert_eq!(scene.state(), scene.wanted, "{}", scene.what);
        }
    }

    #[test]
    fn a_click_in_the_menu_works() {
        for mut scene in scenes() {
            scene.open_menu();
            let add_to = scene.test.frame(vec![]).containing("  Add to playlist")[0].center();
            scene.test.frame(vec![Event::PointerMoved(add_to)]);
            scene.choose("New playlist…");
            assert!(menu_id(&scene.test).is_none() && scene.test.app.dialog.is_some(), "{}: the submenu", scene.what);
        }
        for mut scene in scenes() {
            // the menu of what lies beside in the other tests
            (scene.menu, scene.beside) = (scene.beside, pos2(1.0, 1.0));
            scene.open_menu();
            let entry = scene.entry.clone();
            scene.choose(&entry);
            assert_eq!((menu_id(&scene.test), scene.state()), (None, scene.wanted.clone()), "{}", scene.what);
        }
    }

    #[test]
    fn a_release_that_never_comes_costs_no_click() {
        for (how, after) in [("the focus is lost", vec![]), ("a finger is taken back", vec![Event::PointerGone])] {
            for in_menu in [false, true] {
                for mut scene in scenes() {
                    let what = format!("{}, {how}, in a menu: {in_menu}", scene.what);
                    let before = scene.state();
                    scene.open_menu();
                    scene.test.frame(vec![Event::PointerMoved(scene.beside)]);
                    scene.test.frame(vec![button(scene.beside, true)]);
                    scene.test.frame(after.clone());
                    frames(&mut scene.test, 3);
                    assert_eq!((menu_id(&scene.test), scene.state()), (None, before.clone()), "{what}");
                    if in_menu {
                        scene.open_menu();
                        let entry = scene.entry.clone();
                        scene.choose(&entry);
                        assert_ne!(scene.state(), before, "{what}");
                    } else {
                        click(&mut scene.test, scene.beside, false);
                        assert_eq!(scene.state(), scene.wanted, "{what}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_menu_that_closes_by_itself_costs_no_click() {
        for mut scene in scenes() {
            scene.open_menu();
            let escape = Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
            scene.test.frame(vec![Event::PointerMoved(scene.beside)]);
            scene.test.frame(vec![escape, button(scene.beside, true)]);
            scene.test.frame(vec![button(scene.beside, false)]);
            assert_eq!((menu_id(&scene.test), scene.state()), (None, scene.wanted.clone()), "{}: Escape", scene.what);
        }
        // what the menu belongs to goes away with it
        let mut test = glass();
        test.open_songs(9);
        let song = frames(&mut test, 20).texts("Song 3")[0].center();
        test.press(song, PointerButton::Secondary);
        assert!(menu_id(&test).is_some());
        test.app.home = vec![("Popular".into(), lists("c", "Card"))];
        test.app.open_playlist = None;
        let card = test.frame(vec![]).texts("Card 1")[0].center();
        test.frame(vec![Event::PointerMoved(card), button(card, true)]);
        test.frame(vec![button(card, false)]);
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some("c1"));
    }
}
