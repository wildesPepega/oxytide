//! The drawer at the right edge: panels that the theme has no place for.

use eframe::egui::{self, pos2, vec2, CornerRadius, Id, Rect, RichText, Sense, Ui, UiBuilder};

use super::queue::{close_button, title_before, CLOSE};
use crate::app::{App, NowTab};
use crate::theme::{look, popup_look, with_look};
use crate::ui;

const WIDTH: f32 = 360.0;
pub(super) const SECONDS: f32 = 0.24;
const PADDING: egui::Vec2 = vec2(16.0, 14.0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Drawer {
    Queue,
    Jam,
    Text,
    Credits,
}

impl App {
    pub fn open_drawer(&mut self, what: Drawer) {
        if matches!(what, Drawer::Queue | Drawer::Jam) {
            self.jam_tab = what == Drawer::Jam;
        }
        self.drawer = Some(what);
    }

    /// Lies above both views and below dialogs and menus.
    pub(in crate::app) fn drawer_ui(&mut self, ctx: &egui::Context) {
        let (has_user, has_song) = (self.user.is_some(), self.current.is_some());
        let has_content = |what: &Drawer| has_user && (has_song || !matches!(what, Drawer::Text | Drawer::Credits));
        self.drawer = self.drawer.filter(has_content);
        let t = ctx.animate_bool_with_time_and_easing(Id::new("drawer"), self.drawer.is_some(), SECONDS, egui::emath::easing::cubic_in_out);
        // Sliding out, it still shows what it did.
        self.drawer_content = self.drawer.or(self.drawer_content.filter(|what| t > 0.0 && has_content(what)));
        let (pointer, scrolls) = ctx.input(|input| (input.pointer.latest_pos(), input.raw_scroll_delta != egui::Vec2::ZERO));
        self.drawer_button = self.drawer_button.filter(|button| self.drawer.is_some() && !scrolls && pointer.is_none_or(|at| button.contains(at)));
        let Some(what) = self.drawer_content else { return };

        let is_open = self.drawer.is_some();
        let window = ctx.screen_rect();
        let width = WIDTH.min(window.width());
        let panel = Rect::from_min_size(pos2(window.right() - width * t, window.top()), vec2(width, window.height()));
        let area = egui::Area::new(Id::new("drawer_area"))
            .order(egui::Order::Middle)
            .fixed_pos(window.min)
            .constrain(false)
            .sense(Sense::hover())
            .interactable(is_open);
        if is_open {
            ctx.memory_mut(|memory| memory.set_modal_layer(area.layer()));
        }
        let close = area.show(ctx, |ui| {
            ui.allocate_rect(window, Sense::hover());
            let all = Sense::click_and_drag();
            let beside = is_open && ui.interact(window, ui.id().with("beside"), all).clicked();
            if is_open {
                ui.interact(panel, ui.id().with("panel"), all);
            }
            let close = with_look(popup_look(), || self.drawer_panel(ui, panel, what));
            // Or a second press on the button would hit what covers it, which can be the one that removes a song.
            let again = self.drawer_button.is_some_and(|button| ui.interact(button, ui.id().with("button"), Sense::click()).clicked());
            close || beside || again
        });
        if close.inner && is_open {
            self.drawer = None;
        }
        self.carry_out_wants();
    }

    /// The answer is whether the button to close it was clicked.
    fn drawer_panel(&mut self, ui: &mut Ui, panel: Rect, what: Drawer) -> bool {
        let l = look();
        let round = l.round(14.0);
        let round = CornerRadius { ne: 0, se: 0, ..round };
        ui.painter().add(ui.visuals().popup_shadow.as_shape(panel, round));
        ui.painter().rect_filled(panel, round, l.panel_solid);
        ui.painter().rect_stroke(panel, round, l.outline(), egui::StrokeKind::Inside);
        // Of its own for each content, or they would share their scroll position.
        let builder = UiBuilder::new().id_salt(("drawer", what as u8)).max_rect(panel.shrink2(PADDING));
        let mut ui = ui.new_child(builder);
        ui::use_look(&mut ui);
        ui.set_clip_rect(panel.shrink2(vec2(2.0, PADDING.y)).intersect(ui.clip_rect()));
        let ui = &mut ui;
        let [words, credits] = self.tab_labels(ui);
        let (title, tab) = match what {
            Drawer::Queue | Drawer::Jam => {
                if self.drawer.is_none() {
                    self.end_row_drag(ui.ctx());
                }
                return self.queue_panel(ui);
            }
            Drawer::Text => (words, NowTab::Lyrics),
            Drawer::Credits => (credits, NowTab::Credits),
        };
        let close = drawer_header(ui, title);
        self.drawer_info(ui, tab);
        close
    }
}

fn drawer_header(ui: &mut Ui, title: &str) -> bool {
    let row = ui.horizontal(|ui| {
        ui.add_space(8.0);
        title_before(ui, ui::display(RichText::new(title).size(18.0)), CLOSE);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), close_button).inner
    });
    ui.add_space(8.0);
    row.inner
}

#[cfg(test)]
mod tests {
    use eframe::egui::epaint::text::Glyph;
    use eframe::egui::{pos2, vec2, Event, Id, Key, LayerId, Modifiers, MouseWheelUnit, Order, PointerButton, Pos2, Rect, Shape, Vec2};

    use super::super::tests::{flood, glass, only, themed, WINDOW};
    use super::super::WallKind;
    use super::Drawer;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::{Dialog, NowTab, View as Page};
    use crate::config::RepeatMode;
    use crate::demo::home_sections;
    use crate::model::{Artist, CreditGroup, Lyrics, Saved, SearchResults};
    use crate::net::Ev;
    use crate::theme::layout::{Drawing, What};
    use crate::theme::parts::{Click, GroupStyle, NavPart, Note};
    use crate::theme::read::{has, read, Design};
    use crate::theme::test_fonts::{largest, sized_boxes};
    use crate::transition::TransitionMode;
    use crate::ui::icons;
    use crate::words::tests::with_lines;

    const BOARD: &str = include_str!("../../../examples/themes/board.toml");
    const SMALLEST: &str = include_str!("../../theme/testdata/smallest.toml");
    const MORE: &str = icons::DOTS_THREE;
    const ALL_BUTTONS: &str = "[\"previous\", \"play\", \"next\", \"shuffle\", \"repeat\", \"like\", \"queue\", \"volume\"]";

    const WINDOWS: [Vec2; 5] = [WINDOW, vec2(960.0, 600.0), vec2(700.0, 500.0), vec2(640.0, 400.0), vec2(480.0, 300.0)];

    fn with(design: &str, window: Vec2) -> TestApp {
        let mut test = TestApp::new(window);
        test.pick(read(design).unwrap_or_else(|problem| panic!("{problem} in\n{design}")));
        settled(&mut test);
        test
    }

    fn smallest() -> TestApp {
        with(SMALLEST, WINDOW)
    }

    /// [`SMALLEST`] with other `rows` in place of its settings, and a `nav` that only shows these parts.
    fn with_text_nav(rows: &str, heights: &str, show: &str) -> String {
        SMALLEST
            .replacen("\nsettings\n", &format!("\n{rows}\n"), 1)
            .replacen("\"44\"", heights, 1)
            .replacen("[detail]", &format!("[main.nav]\nstyle = \"text\"\nshow = [{show}]\n[detail]"), 1)
    }

    /// Its page would be 0 points high without smaller rows.
    fn squeezed(window: Vec2) -> TestApp {
        let row = window.y / 2.0;
        with(&SMALLEST.replace("rows = [\"1fr\", \"60\", \"44\"]", &format!("rows = [\"1fr\", {row}, {row}]")), window)
    }

    /// Whether all of a text that is exactly `label` can be seen on the page, or can once it is scrolled.
    fn on_page(test: &mut TestApp, label: &str) -> bool {
        settled(test);
        let page = test.app.rects.needed[0].unwrap().intersect(Rect::from_min_size(Pos2::ZERO, test.window)).expand(1.0);
        scrolled(test, page.center(), &|drawn| drawn.texts(label).into_iter().find(|text| page.contains_rect(*text))).is_some()
    }

    /// Turns the wheel at `pos` until there is what `find` looks for.
    fn scrolled(test: &mut TestApp, pos: Pos2, find: &dyn Fn(&Drawn) -> Option<Rect>) -> Option<Rect> {
        for _ in 0..30 {
            let found = find(&settled(test));
            if found.is_some() {
                return found;
            }
            test.frame(vec![Event::PointerMoved(pos)]);
            test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -30.0), modifiers: Modifiers::NONE }]);
        }
        None
    }

    fn detailed(design: &str, detail: &str) -> TestApp {
        let start = design.find("[detail]").unwrap();
        let mut test = with(&format!("{}[detail]\n{detail}", &design[..start]), WINDOW);
        open_detail(&mut test);
        test
    }

    fn open_detail(test: &mut TestApp) {
        test.app.now_open = true;
        settled(test);
        test.app.info_for = Some(2);
        test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: "Alpha\nBeta".into(), synced: vec![] });
        test.app.credits = Some(vec![CreditGroup { role: "Composer".into(), people: vec![("Clara".into(), Some(7))] }]);
        settled(test);
    }

    /// Once everything that slides has arrived.
    fn settled(test: &mut TestApp) -> Drawn {
        for _ in 0..5 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    /// Somewhere in what lies on top. Its last text can be in the margin, where the wheel does nothing.
    fn on_top(test: &mut TestApp) -> Pos2 {
        let text = settled(test).containing("").last().map_or(Pos2::ZERO, |text| text.center());
        let area = test.ctx.layer_id_at(text).and_then(|layer| test.ctx.memory(|memory| memory.area_rect(layer.id)));
        area.map_or(text, |area| pos2(text.x, area.center().y))
    }

    /// Whether `text` is in the lyrics or credits, which can be in the view or in the drawer.
    fn can_read(test: &mut TestApp, text: &str) -> bool {
        let column = test.app.rects.places.iter().find(|(name, _)| name == "lyrics" && test.app.drawer.is_none()).map(|(_, column)| column.center());
        let pos = column.unwrap_or_else(|| on_top(test));
        scrolled(test, pos, &|drawn| drawn.containing(text).last().copied()).is_some()
    }

    /// Clicks the topmost text with `label` in it. If there is none, it scrolls what lies on top.
    #[track_caller]
    fn choose(test: &mut TestApp, label: &str) -> Drawn {
        let top = on_top(test);
        let place = scrolled(test, top, &|drawn| drawn.containing(label).last().copied());
        let place = place.unwrap_or_else(|| panic!("there is no \"{label}\""));
        let icon = place.left_center() + vec2(5.0, 0.0);
        // in a small window, a menu in a menu leaves only the icons of the outer one free
        let is_covered = test.ctx.layer_id_at(place.center()) != test.ctx.layer_id_at(icon);
        test.click(if is_covered { icon } else { place.center() });
        settled(test)
    }

    fn key(test: &mut TestApp, key: Key, modifiers: Modifiers) -> Drawn {
        test.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        settled(test)
    }

    fn press(test: &mut TestApp, pos: Pos2, pressed: bool) {
        test.frame(vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
    }

    #[track_caller]
    fn from_menu(test: &mut TestApp, button: &str, entries: &[&str]) -> Drawn {
        let mut drawn = choose(test, button);
        for entry in entries {
            drawn = choose(test, entry);
        }
        drawn
    }

    /// Where exactly `text` is in the element with this `name`, or one like `title-small`.
    fn in_element(test: &mut TestApp, name: &str, text: &str) -> Option<Pos2> {
        let drawn = settled(test);
        let area = test.app.rects.places.iter().find(|(own, _)| own.split('-').next() == Some(name))?.1;
        drawn.texts(text).into_iter().map(|text| text.center()).find(|at| area.contains(*at))
    }

    /// Beside everything else in the area of the main view where a click opens the detail view.
    fn on_the_area(test: &mut TestApp) -> Option<Pos2> {
        fn opens(drawing: &Drawing) -> Option<&str> {
            drawing.cells.iter().find_map(|cell| {
                let (style, inner) = match &cell.what {
                    What::Group(inner, GroupStyle(style)) => (style, Some(inner)),
                    What::Piece(piece) => (&piece.style, None),
                };
                if style.click == Some(Click::Detail) { Some(cell.name.as_str()) } else { inner.and_then(|inner| opens(inner)) }
            })
        }
        settled(test);
        let design = test.app.design.clone();
        let name = opens(design.main.drawing(test.window.x)).filter(|_| !test.app.now_open)?;
        test.app.rects.places.iter().find(|(own, _)| own == name).map(|(_, area)| area.left_bottom() + vec2(3.0, -3.0))
    }

    /// Whether the text in the search field can be seen, which is in the view or at the top of the page.
    fn is_typed(test: &mut TestApp, text: &str) -> bool {
        test.app.view == Page::Search && test.app.search_query == text && (in_element(test, "search", text).is_some() || on_page(test, text))
    }

    fn open_the_jam(test: &mut TestApp) {
        settled(test);
        let entry = if test.app.queue_is_in_drawer() { "Open the jam" } else { "Jam" };
        settings_menu(test, entry);
    }

    fn sees_the_jam(test: &mut TestApp) -> bool {
        test.app.drawer == Some(Drawer::Jam) && test.app.jam_tab || in_element(test, "queue", "Code").is_some()
    }

    fn on_the_jam_note(test: &mut TestApp) -> Option<Pos2> {
        let (_, note) = test.app.status(&[Note::Jam])?;
        in_element(test, "status", &note)
    }

    /// From the settings menu, or without it where the view has a place for the entry.
    #[track_caller]
    fn settings_menu(test: &mut TestApp, entry: &str) -> Drawn {
        let icon = match entry {
            "Home" => icons::HOUSE,
            "Search" => icons::MAGNIFYING_GLASS,
            // It opens the library, where the playlists have their names.
            "Playlists" => icons::CARET_DOUBLE_RIGHT,
            own => own,
        };
        let direct = in_element(test, "nav", entry).filter(|_| entry != "Settings");
        let direct = direct.or_else(|| ["home", "search", "nav"].into_iter().filter(|_| icon != entry).find_map(|piece| in_element(test, piece, icon)));
        if let Some(at) = direct {
            // In its first frame, a tooltip can lie over its own button and take the click.
            test.frame(vec![Event::PointerMoved(at)]);
            settled(test);
            test.click(at);
            return settled(test);
        }
        match in_element(test, "nav", "Settings") {
            Some(at) => {
                test.click(at);
                choose(test, entry)
            }
            None if settled(test).contains(icons::GEAR) => from_menu(test, icons::GEAR, &[entry]),
            None if entry == "Settings" => from_menu(test, MORE, &["Settings", "Settings"]),
            None => from_menu(test, MORE, &["Settings", entry]),
        }
    }

    /// From the "…" menu, or without it where the drawing has a button or a place for it.
    #[track_caller]
    fn more(test: &mut TestApp, entry: &str) -> Drawn {
        let icon = match entry {
            "Queue" => icons::QUEUE,
            "Shuffle" => icons::SHUFFLE,
            "Repeat" => icons::REPEAT,
            "Previous" => icons::SKIP_BACK,
            "Next" => icons::SKIP_FORWARD,
            "Add to Liked Songs" => icons::HEART,
            "Full-screen player" => icons::ARROWS_OUT_SIMPLE,
            own => own,
        };
        let area = on_the_area(test).filter(|_| entry == "Full-screen player");
        match area.or_else(|| in_element(test, "controls", icon)).or_else(|| in_element(test, "tabs", entry)) {
            Some(at) => {
                test.click(at);
                settled(test)
            }
            None => from_menu(test, MORE, &[entry]),
        }
    }

    /// Where a second of the current song is on the timeline, if there is one, once it is at rest.
    fn on_timeline(test: &mut TestApp, time: f64) -> Option<Pos2> {
        for _ in 0..60 {
            test.frame(vec![]);
        }
        let scene = test.app.stage.scene.as_ref()?;
        Some(pos2(scene.area.left() + test.app.stage.view.x_of(time, &scene.now, scene.zooms), scene.area.center().y))
    }

    /// The cover of this song on the queue level, if that is what stands in for the queue.
    fn on_queue_level(test: &mut TestApp, id: u64) -> Option<Pos2> {
        if !test.app.now_open || !test.app.has_queue_level() {
            return None;
        }
        assert_eq!(test.app.drawer, None);
        test.step = 1.0 / 60.0;
        for _ in 0..400 {
            test.frame(vec![]);
        }
        test.app.stage.drawn.iter().find(|(own, _)| *own == id).map(|(_, cover)| cover.center)
    }

    /// Where exactly `text` is in the queue, which can be in the view or in the drawer.
    #[track_caller]
    fn in_queue(test: &mut TestApp, text: &str) -> Pos2 {
        let top = on_top(test);
        let column = test.app.rects.places.iter().find(|(name, _)| name == "queue" && test.app.drawer.is_none()).map(|(_, column)| *column);
        let is_there = |at: &Rect| column.is_none_or(|column| column.contains(at.center()));
        let place = scrolled(test, column.map_or(top, |column| column.center()), &|drawn| drawn.texts(text).into_iter().rfind(is_there));
        place.unwrap_or_else(|| panic!("there is no \"{text}\" in the queue")).center()
    }

    /// What it is, and how the app gets there. The answer is whether it did.
    type Function = (&'static str, fn(&mut TestApp) -> bool);

    /// Every function of today's app, and how to get to it in a theme that has only
    /// `content`, `controls` with `play`, and `settings`.
    const FUNCTIONS: &[Function] = &[
        ("home", |test| {
            test.app.view = Page::Search;
            settings_menu(test, "Home");
            test.app.view == Page::Playlists && test.app.open_playlist.is_none() && on_page(test, "Home") && on_page(test, "Your playlists")
        }),
        ("search", |test| {
            settings_menu(test, "Search");
            test.frame(vec![Event::Text("neon".into())]);
            is_typed(test, "neon")
        }),
        ("search with the keyboard", |test| {
            key(test, Key::F, Modifiers::COMMAND);
            test.frame(vec![Event::Text("neon".into())]);
            is_typed(test, "neon")
        }),
        ("the results of a search", |test| {
            settings_menu(test, "Search");
            test.frame(vec![Event::Text("neon".into())]);
            test.app.results = Some(SearchResults { tracks: vec![song(41), song(42)], ..Default::default() });
            is_typed(test, "neon") && on_page(test, "Song 41")
        }),
        ("a playlist", |test| {
            settings_menu(test, "Playlists");
            choose(test, "Evening");
            test.app.open_playlist.as_ref().is_some_and(|open| open.title == "Evening")
                && test.app.drawer.is_none()
                && on_page(test, "Evening")
        }),
        ("the mixes", |test| {
            test.app.home = home_sections();
            let design = test.app.design.clone();
            let mut drawings = design.main.narrow.iter().map(|(_, narrow)| narrow).chain([&design.main.wide]);
            // Without the entry, Home has them.
            if !drawings.any(|drawing| has(drawing, &|piece| piece.leads_to(NavPart::Mixes))) {
                settings_menu(test, "Home");
                return on_page(test, "Daily Mix 1");
            }
            settings_menu(test, "Mixes");
            for _ in 0..2 {
                settled(test);
            }
            test.app.wall.is_open && test.app.wall.kind == WallKind::Mixes && on_page(test, "Daily Mix 1")
        }),
        ("the artists", |test| {
            let artist = Artist { id: 7, name: "Marlow".into(), picture: None };
            test.app.saved = vec![Saved { added: None, list: artist.as_list() }];
            settled(test);
            if test.app.rects.missing.artists {
                settings_menu(test, "Artists");
            } else if let Some(word) = in_element(test, "nav", "Artists") {
                // the word opens the wall; in the library with its covers it only stands above the names
                test.click(word);
                settled(test);
            } else {
                settings_menu(test, "Playlists");
            }
            choose(test, "Marlow");
            test.app.view == Page::Artist && test.app.current_artist == Some(7)
        }),
        ("a new playlist", |test| {
            settings_menu(test, "Playlists");
            choose(test, icons::PLUS);
            matches!(test.app.dialog, Some(Dialog::Create { .. }))
        }),
        ("import", |test| {
            settings_menu(test, "Search");
            test.frame(vec![Event::Text("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".into())]);
            settled(test);
            test.app.import.is_some()
        }),
        ("the filter for downloads", |test| {
            test.app.downloads.sign_in(1);
            settings_menu(test, "Playlists");
            choose(test, icons::DOWNLOAD_SIMPLE);
            test.app.library_downloads
        }),
        ("settings", |test| {
            settings_menu(test, "Settings");
            test.app.settings_open
        }),
        ("settings with the keyboard", |test| {
            key(test, Key::Comma, Modifiers::COMMAND);
            test.app.settings_open
        }),
        ("the rewind", |test| {
            test.app.today = || (2026, 12);
            settings_menu(test, "Your 2026 Rewind");
            test.app.view == Page::Rewind
        }),
        ("signing out", |test| {
            settings_menu(test, "Sign out");
            test.app.user.is_none()
        }),
        ("the WinAMP look", |test| {
            settings_menu(test, "WinAMP look");
            test.app.winamp.is_some()
        }),
        ("starting a jam", |test| {
            settings_menu(test, "Start a jam");
            matches!(test.app.dialog, Some(Dialog::JamStart { .. }))
        }),
        ("joining a jam", |test| {
            settings_menu(test, "Join a jam");
            matches!(test.app.dialog, Some(Dialog::JamJoin { .. }))
        }),
        ("the jam", |test| {
            test.app.join_silent_jam();
            open_the_jam(test);
            sees_the_jam(test)
        }),
        ("the queue in the detail view", |test| {
            open_detail(test);
            more(test, "Queue");
            let song = on_queue_level(test, 4).unwrap_or_else(|| in_queue(test, "Song 4"));
            test.click(song);
            test.app.queue_index == 3 && test.app.shows_detail()
        }),
        ("the jam in the detail view", |test| {
            test.app.join_silent_jam();
            open_detail(test);
            match on_the_jam_note(test) {
                Some(at) => {
                    test.click(at);
                    settled(test);
                }
                None => {
                    open_the_jam(test);
                }
            }
            sees_the_jam(test)
        }),
        ("the detail view", |test| {
            more(test, "Full-screen player");
            test.app.shows_detail()
        }),
        ("the detail view with the keyboard", |test| {
            key(test, Key::F, Modifiers::NONE);
            test.app.shows_detail()
        }),
        ("back from the detail view", |test| {
            open_detail(test);
            choose(test, icons::ARROWS_IN_SIMPLE);
            !test.app.now_open
        }),
        ("lyrics", |test| {
            open_detail(test);
            let label = if test.app.stage.scene.is_some() { "Full lyrics" } else { "Lyrics" };
            more(test, label);
            can_read(test, "Beta")
        }),
        ("a line of the lyrics", |test| {
            open_detail(test);
            test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: vec![(0.0, "Alpha".into()), (50.0, "Beta".into())] });
            let label = if test.app.stage.scene.is_some() { "Full lyrics" } else { "Lyrics" };
            more(test, label);
            choose(test, "Beta");
            test.app.position == 50.0
        }),
        ("credits", |test| {
            open_detail(test);
            more(test, "Credits");
            can_read(test, "Clara")
        }),
        ("a song in the queue", |test| {
            more(test, "Queue");
            let song = on_queue_level(test, 4).unwrap_or_else(|| in_queue(test, "Song 4"));
            test.click(song);
            test.app.queue_index == 3
        }),
        ("a song less in the queue", |test| {
            more(test, "Queue");
            let song = on_queue_level(test, 3).unwrap_or_else(|| in_queue(test, "Song 3"));
            test.frame(vec![Event::PointerMoved(song)]);
            let button = *settled(test).texts(icons::X).last().unwrap();
            test.click(button.center());
            test.app.queue.iter().all(|track| track.id != 3) && test.app.queue.len() == 3
        }),
        ("an empty queue", |test| {
            more(test, "Queue");
            let clear = match on_queue_level(test, 2) {
                Some(_) => settled(test).texts("Clear").last().unwrap().center(),
                None => in_queue(test, "Clear"),
            };
            test.click(clear);
            settled(test);
            test.app.upcoming().is_empty()
        }),
        ("like", |test| {
            more(test, "Add to Liked Songs");
            test.app.liked_ids.contains(&2)
        }),
        ("volume", |test| {
            test.app.cfg.volume = 0.5;
            key(test, Key::ArrowUp, Modifiers::NONE);
            test.app.cfg.volume > 0.5
        }),
        ("mute", |test| {
            more(test, icons::SPEAKER_HIGH);
            test.app.cfg.volume == 0.0
        }),
        ("shuffle", |test| {
            more(test, "Shuffle");
            test.app.cfg.shuffle
        }),
        ("repeat", |test| {
            more(test, "Repeat");
            test.app.cfg.repeat != RepeatMode::Off
        }),
        ("pause", |test| {
            // While a song loads, the app itself remembers whether it is to play.
            test.app.loading = Some(2);
            test.app.autoplay = true;
            choose(test, icons::PAUSE);
            !test.app.autoplay
        }),
        ("pause with the keyboard", |test| {
            test.app.loading = Some(2);
            test.app.autoplay = true;
            key(test, Key::Space, Modifiers::NONE);
            !test.app.autoplay
        }),
        ("the previous song", |test| {
            test.app.position = 0.0;
            more(test, "Previous");
            test.app.queue_index == 0
        }),
        ("the next song", |test| {
            more(test, "Next");
            test.app.queue_index == 2
        }),
        ("a place in the song", |test| {
            key(test, Key::ArrowRight, Modifiers::NONE);
            test.app.position == 110.0
        }),
        ("a place in the song with the mouse", |test| {
            open_detail(test);
            if let Some(at) = on_timeline(test, 50.0) {
                test.click(at);
                return (test.app.position - 50.0).abs() < 1.0 && test.app.queue_index == 1;
            }
            more(test, "Lyrics");
            test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: vec![(0.0, "Alpha".into()), (50.0, "Beta".into())] });
            choose(test, "Beta");
            test.app.position == 50.0
        }),
        ("a place in the next song", |test| {
            open_detail(test);
            if let Some(at) = on_timeline(test, 210.0) {
                test.click(at);
                return (test.app.position - 10.0).abs() < 1.0 && test.app.queue_index == 2;
            }
            more(test, "Next");
            key(test, Key::ArrowRight, Modifiers::NONE);
            test.app.queue_index == 2 && test.app.position == 10.0
        }),
        ("the song's album from the detail view", |test| {
            open_detail(test);
            match in_element(test, "title", "Song 2") {
                Some(at) => {
                    test.click(at);
                }
                None => {
                    from_menu(test, MORE, &["Song", "Go to album"]);
                }
            }
            !test.app.now_open && test.app.open_playlist.as_ref().is_some_and(|open| open.title == "Album 2")
        }),
        ("the artist from the detail view", |test| {
            open_detail(test);
            match in_element(test, "artist", "Artist 2") {
                Some(at) => {
                    test.click(at);
                }
                None => {
                    from_menu(test, MORE, &["Song", "Go to artist"]);
                }
            }
            !test.app.now_open && test.app.view == Page::Artist
        }),
        ("home from the detail view", |test| {
            test.app.view = Page::Search;
            open_detail(test);
            from_menu(test, MORE, &["Settings", "Home"]);
            !test.app.now_open && test.app.view == Page::Playlists
        }),
        ("the playlists from the detail view", |test| {
            open_detail(test);
            from_menu(test, MORE, &["Settings", "Playlists"]);
            !test.app.now_open && on_page(test, "Evening")
        }),
        ("search from the detail view", |test| {
            open_detail(test);
            from_menu(test, MORE, &["Settings", "Search"]);
            test.frame(vec![Event::Text("neon".into())]);
            !test.app.now_open && test.app.view == Page::Search && test.app.search_query == "neon"
        }),
        ("settings from the detail view", |test| {
            open_detail(test);
            from_menu(test, MORE, &["Settings", "Settings"]);
            test.app.settings_open
        }),
        ("closing the detail view with the keyboard", |test| {
            open_detail(test);
            key(test, Key::Escape, Modifiers::NONE);
            let by_escape = !test.app.now_open;
            open_detail(test);
            key(test, Key::F, Modifiers::NONE);
            by_escape && !test.app.now_open
        }),
        ("the song's menu", |test| {
            match in_element(test, "title", "Song 2") {
                Some(title) => {
                    test.press(title, PointerButton::Secondary);
                    choose(test, "Go to album");
                }
                None => {
                    from_menu(test, MORE, &["Song", "Go to album"]);
                }
            }
            test.app.open_playlist.as_ref().is_some_and(|open| open.title == "Album 2")
        }),
    ];

    #[test]
    fn the_smallest_theme_reaches_everything() {
        type Start = fn() -> TestApp;
        let themes: [(&str, Start); 6] = [
            ("smallest", smallest),
            ("a nav with nothing but the settings", || with(&with_text_nav("nav", "\"300\"", "\"settings\""), WINDOW)),
            ("a nav with nothing", || with(&with_text_nav("settings\nnav", "\"44\", \"300\"", ""), WINDOW)),
            ("squeezed", || squeezed(WINDOW)),
            ("high lines", || smallest().in_font(sized_boxes(500, 2000))),
            ("wide letters", || smallest().in_font(sized_boxes(1000, 1200))),
        ];
        for (theme, start) in themes {
            assert_eq!(missed(start), [""; 0], "{theme}");
        }
    }

    /// What cannot be reached in the app as `start` gives it.
    fn missed(start: impl Fn() -> TestApp) -> Vec<&'static str> {
        let reached = |function: &Function| {
            let mut test = start();
            test.app.cfg.repeat = RepeatMode::Off;
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| function.1(&mut test))).unwrap_or(false)
        };
        FUNCTIONS.iter().filter(|function| !reached(function)).map(|(name, _)| *name).collect()
    }

    #[test]
    fn nothing_is_lost_in_flood() {
        for window in WINDOWS {
            assert_eq!(missed(|| flood(window)), [""; 0], "{window:?}");
            let mut test = flood(window);
            open_detail(&mut test);
            assert!(on_timeline(&mut test, 50.0).is_some(), "{window:?}");
        }
    }

    /// Those with views of their own, by their file names.
    fn examples() -> Vec<(String, String)> {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/themes");
        let files = std::fs::read_dir(folder).unwrap().map(|file| file.unwrap().path());
        let texts = files.map(|path| (path.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&path).unwrap()));
        texts.filter(|(_, text)| text.lines().any(|line| line.starts_with("format"))).collect()
    }

    #[test]
    fn nothing_is_lost_in_the_examples() {
        let lost = |(name, text): &(String, String)| {
            let lost = WINDOWS.map(|window| (window, missed(|| with(text, window))));
            lost.into_iter().filter(|(_, lost)| !lost.is_empty()).map(|(window, lost)| format!("{name} {window:?}: {lost:?}")).collect::<Vec<_>>()
        };
        let lost: Vec<String> = examples().iter().flat_map(lost).collect();
        assert!(lost.is_empty(), "{}", lost.join("\n"));
    }

    #[test]
    fn the_examples_show_the_title_of_the_song() {
        const TITLE: &str = "Midnight Skyline";
        for name in ["sidecar", "songbook", "marquee"] {
            let text = examples().into_iter().find(|(file, _)| *file == format!("{name}.toml")).unwrap().1;
            for (window, in_detail) in WINDOWS.into_iter().flat_map(|window| [(window, false), (window, true)]) {
                // The page takes all of this one.
                if name == "marquee" && window.x < 760.0 && !in_detail {
                    continue;
                }
                let mut test = with(&text, window);
                test.app.current.as_mut().unwrap().title = TITLE.into();
                test.app.now_open = in_detail;
                let drawn = settled(&mut test);
                let title = test.app.rects.places.iter().find(|(own, _)| own.starts_with("title")).unwrap().1;
                let letters = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                    Shape::Text(shape) if shape.galley.text() == TITLE && title.contains(shape.visual_bounding_rect().center()) => {
                        let is_seen = |glyph: &Glyph| TITLE.contains(glyph.chr) && clipped.clip_rect.contains(shape.pos + glyph.logical_rect().center().to_vec2());
                        Some(shape.galley.rows.iter().flat_map(|row| &row.glyphs).filter(|glyph| is_seen(glyph)).count())
                    }
                    _ => None,
                });
                let letters = letters.max().unwrap_or(0);
                assert!(letters >= 8, "{name} {window:?}, detail view: {in_detail}: {letters} letters");
            }
        }
    }

    #[test]
    fn floods_detail_view_says_what_the_old_one_said() {
        for window in [WINDOW, vec2(960.0, 600.0), vec2(700.0, 500.0), vec2(640.0, 300.0)] {
            let mut test = flood(window);
            open_detail(&mut test);
            let buttons = |test: &mut TestApp| settled(test).texts(icons::QUEUE).len();
            let before = buttons(&mut test);
            test.app.cfg.transition = TransitionMode::Crossfade;
            let (_, note) = test.app.status(&[Note::Crossfade]).unwrap();
            assert!(in_element(&mut test, "status", &note).is_some(), "{window:?}: {note}");
            assert!(before == 1 && buttons(&mut test) == 1, "{window:?}: the note takes the room of a button");
            test.app.join_silent_jam();
            assert!(on_the_jam_note(&mut test).is_some(), "{window:?}");
        }
    }

    #[test]
    fn in_the_main_view_the_lyrics_are_called_lyrics() {
        // Too narrow for lyrics in this view.
        let mut test = flood(vec2(600.0, 700.0));
        test.app.open_drawer(Drawer::Text);
        let drawn = settled(&mut test);
        assert!(drawn.contains("Lyrics") && !drawn.contains("Full lyrics"));
    }

    #[test]
    fn floods_main_view_does_not_change_with_what_its_detail_view_leaves_out() {
        const LAST: &[(&str, &str)] = &[("volume", icons::SPEAKER_HIGH), ("queue", icons::QUEUE), ("detail", icons::ARROWS_OUT_SIMPLE), ("more", MORE)];
        const ENTRIES: [&str; 8] = ["Add to Liked Songs", "Queue", "Lyrics", "Full lyrics", "Credits", "Full-screen player", "Song", "Settings"];
        // The end of its row and where that is, how long the line of the volume is, and what is in the menu.
        for (width, last, slider, entries) in [
            (480.0, "more 454", 0.0, "Add to Liked Songs, Queue, Full-screen player"),
            (639.0, "more 608", 0.0, "Queue, Full-screen player"),
            (640.0, "more 609", 0.0, "Queue, Full-screen player"),
            (700.0, "more 667", 0.0, "Queue, Full-screen player"),
            (701.0, "volume 577, queue 668", 36.0, ""),
            (781.0, "volume 613, queue 746", 77.0, ""),
            (782.0, "volume 613, queue 704, detail 746", 36.0, ""),
            (800.0, "volume 621, queue 722, detail 764", 45.0, ""),
            (899.0, "volume 676, queue 818, detail 860", 86.0, ""),
            (900.0, "volume 677, queue 819, detail 861", 86.0, ""),
            (1440.0, "volume 1200, queue 1341, detail 1383", 86.0, ""),
        ] {
            let mut test = flood(vec2(width, 600.0));
            let drawn = settled(&mut test);
            let row = test.app.rects.places.iter().find(|(name, _)| name == "controls").unwrap().1;
            let shown = LAST.iter().flat_map(|(name, icon)| drawn.texts(icon).into_iter().map(move |at| format!("{name} {:.0}", at.center().x)));
            let shown = Vec::from_iter(shown).join(", ");
            let lines = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                Shape::Rect(line) if line.rect.height() == 4.0 && row.contains(line.rect.center()) => Some(line.rect.width()),
                _ => None,
            });
            let line = lines.fold(0.0, f32::max).round();
            let in_menu = drawn.texts(MORE).first().map_or(String::new(), |more| {
                test.click(more.center());
                let menu = settled(&mut test);
                ENTRIES.into_iter().filter(|entry| menu.contains(&format!("  {entry}"))).collect::<Vec<_>>().join(", ")
            });
            assert_eq!((shown.as_str(), line, in_menu.as_str()), (last, slider, entries), "{width}");
        }
    }

    #[test]
    fn a_main_view_lists_the_lyrics_that_a_detail_view_without_levels_leaves_out() {
        const WITH_TABS: &str = "columns = [\"1fr\", \"44\"]\nrows = [\"44\", \"1fr\", \"60\"]\nlayout = \"\"\"\ntabs close\nlyrics lyrics\ncontrols controls\n\"\"\"\n";
        const WITHOUT: &str = "columns = [\"1fr\"]\nrows = [\"1fr\"]\nlayout = \"controls\"\n";
        let main = &SMALLEST[..SMALLEST.find("[detail]").unwrap()];
        for (wide, narrow, lacking, having) in [(WITH_TABS, WITHOUT, 600.0, WINDOW.x), (WITHOUT, WITH_TABS, WINDOW.x, 600.0)] {
            let design = format!("{main}[detail]\n{wide}[detail.controls]\nbuttons = [\"play\"]\n[detail.tabs]\nstyle = \"switch\"\n[[detail.narrow]]\nbelow = 900\n{narrow}");
            for (width, is_there) in [(lacking, true), (having, false)] {
                let mut test = with(&design, vec2(width, 700.0));
                let menu = choose(&mut test, MORE);
                let entries = ["Lyrics", "Credits", "Song", "Full-screen player"].map(|entry| menu.contains(&format!("  {entry}")));
                assert_eq!(entries, [is_there, is_there, true, true], "{width} in\n{design}");
            }
        }
    }

    /// The letters of the title of song 2, and a place beside them.
    fn on_the_title(test: &mut TestApp) -> (Pos2, Pos2) {
        let letters = in_element(test, "title", "Song 2").expect("the title");
        let (_, cell) = test.app.rects.places.iter().find(|(name, area)| name.starts_with("title") && area.contains(letters)).unwrap();
        (letters, pos2(cell.right() - 3.0, letters.y))
    }

    const FLOODS: [Vec2; 5] = [vec2(480.0, 600.0), vec2(640.0, 600.0), vec2(899.0, 600.0), vec2(900.0, 600.0), WINDOW];

    #[test]
    fn a_right_click_on_the_title_opens_the_menu_of_its_song() {
        for in_detail in [true, false] {
            let start = |mut test: TestApp| {
                test.app.now_open = in_detail;
                settled(&mut test);
                test
            };
            for window in FLOODS {
                for is_beside in [false, true] {
                    let mut test = start(flood(window));
                    let (letters, beside) = on_the_title(&mut test);
                    let menu = test.press(if is_beside { beside } else { letters }, PointerButton::Secondary);
                    assert!(menu.contains("Add to queue"), "{window:?}, detail view: {in_detail}, beside: {is_beside}");
                }
            }
            for (name, test) in [("glass", glass()), ("board", with(BOARD, WINDOW))] {
                let mut test = start(test);
                let (letters, _) = on_the_title(&mut test);
                assert!(test.press(letters, PointerButton::Secondary).contains("Add to queue"), "{name}, detail view: {in_detail}");
            }
        }
    }

    #[test]
    fn the_menu_of_the_title_stays_on_its_song() {
        for window in FLOODS {
            for is_beside in [false, true] {
                let mut test = flood(window);
                open_detail(&mut test);
                let (letters, beside) = on_the_title(&mut test);
                let at = if is_beside { beside } else { letters };
                test.press(at, PointerButton::Secondary);
                test.app.advance(false);
                assert_eq!(test.app.current.as_ref().unwrap().id, 3);
                assert!(settled(&mut test).contains("Add to queue"), "{window:?}, beside: {is_beside}: it closed");
                choose(&mut test, "Add to queue");
                assert_eq!(test.app.queue.last().unwrap().id, 2, "{window:?}, beside: {is_beside}");

                assert!(!settled(&mut test).contains("Add to queue"));
                test.press(at, PointerButton::Secondary);
                choose(&mut test, "Add to queue");
                assert_eq!(test.app.queue.last().unwrap().id, 3, "{window:?}, beside: {is_beside}: a new menu");
            }
        }
    }

    /// LRCLIB's lyrics are shown for song 2.
    fn show_lrclib(test: &mut TestApp) {
        (test.app.cfg.word_lyrics, test.app.info_for) = (true, Some(2));
        test.events.send(Ev::Lyrics { track_id: 2, lyrics: Some(Lyrics::default()) }).unwrap();
        test.events.send(Ev::WordLyrics { track_id: 2, answer: with_lines() }).unwrap();
        settled(test);
        assert!(test.app.lyrics.as_ref().is_some_and(|lyrics| lyrics.synced[0].1 == "Of LRCLIB"));
    }

    #[test]
    fn the_menu_of_a_song_switches_lrclibs_lyrics() {
        const HIDE: &str = "Hide LRCLIB lyrics for this song";
        const USE: &str = "Use LRCLIB lyrics for this song";
        type Open = fn(&mut TestApp) -> Drawn;
        let on_title: Open = |test| {
            let (letters, _) = on_the_title(test);
            test.press(letters, PointerButton::Secondary);
            settled(test)
        };
        let in_more: Open = |test| from_menu(test, MORE, &["Song"]);
        for (what, mut test, open) in [("flood", flood(WINDOW), on_title), ("glass", glass(), on_title), ("the menu with the dots", smallest(), in_more)] {
            let close = |test: &mut TestApp| drop((0..2).map(|_| key(test, Key::Escape, Modifiers::NONE)).last());
            let menu = open(&mut test);
            assert!(menu.contains("Add to queue") && !menu.contains("LRCLIB"), "{what}: it shows TIDAL's");
            close(&mut test);
            show_lrclib(&mut test);
            let menu = open(&mut test);
            assert!(menu.contains(HIDE) && !menu.contains(USE), "{what}");
            choose(&mut test, HIDE);
            assert_eq!(test.app.cfg.word_lyrics_off, [2], "{what}");
            assert!(test.app.dirty && test.app.lyrics.as_ref().is_some_and(|lyrics| lyrics.synced.is_empty()), "{what}");
            close(&mut test);
            let menu = open(&mut test);
            assert!(menu.contains(USE) && !menu.contains(HIDE), "{what}");
            close(&mut test);
            test.app.cfg.word_lyrics = false;
            let menu = open(&mut test);
            assert!(menu.contains("Add to queue") && !menu.contains("LRCLIB"), "{what}: the setting is off");
            close(&mut test);
            test.app.cfg.word_lyrics = true;
            open(&mut test);
            choose(&mut test, USE);
            assert!(test.app.cfg.word_lyrics_off.is_empty(), "{what}");
            assert!(test.app.lyrics.as_ref().is_some_and(|lyrics| !lyrics.synced.is_empty()), "{what}");
        }
    }

    #[test]
    fn a_song_in_a_list_offers_only_to_use_lrclib_again() {
        let mut test = glass();
        test.open_songs(4);
        show_lrclib(&mut test);
        test.app.cfg.word_lyrics_off = vec![3];
        for (song, wanted) in [("Song 3", Some("Use LRCLIB")), ("Song 4", None)] {
            let row = *settled(&mut test).texts(song).first().unwrap();
            let menu = test.press(row.center(), PointerButton::Secondary);
            assert!(menu.contains("Add to queue"), "{song}");
            assert_eq!(menu.contains("LRCLIB"), wanted.is_some(), "{song}");
            assert!(wanted.is_none_or(|wanted| menu.contains(wanted)), "{song}");
            key(&mut test, Key::Escape, Modifiers::NONE);
        }
    }

    #[test]
    fn a_left_click_on_the_title_does_what_it_did() {
        for window in FLOODS {
            for in_detail in [true, false] {
                let mut test = flood(window);
                test.app.now_open = in_detail;
                let (letters, _) = on_the_title(&mut test);
                test.click(letters);
                let open = test.app.open_playlist.as_ref().map(|open| open.title.as_str());
                assert_eq!((open, test.app.now_open), (Some("Album 2"), false), "{window:?}, {in_detail}");
            }
            // A video has no album, and its title is no link.
            let mut test = flood(window);
            test.app.current.as_mut().unwrap().album = None;
            let (letters, _) = on_the_title(&mut test);
            assert!(test.press(letters, PointerButton::Secondary).contains("Add to queue"), "{window:?}: a video");
            key(&mut test, Key::Escape, Modifiers::NONE);
            test.click(letters);
            assert!(test.app.now_open, "{window:?}: the area below the title of a video");
            let (letters, _) = on_the_title(&mut test);
            assert!(test.press(letters, PointerButton::Secondary).contains("Add to queue"), "{window:?}: a video in the detail view");
        }
    }

    #[test]
    fn the_song_stays_in_the_menu_of_the_narrow_drawings() {
        for (window, is_there) in FLOODS.into_iter().zip([true, true, true, false, false]) {
            let mut test = flood(window);
            open_detail(&mut test);
            assert_eq!(choose(&mut test, MORE).contains("  Song"), is_there, "{window:?}");
        }
    }

    #[test]
    fn the_words_of_a_song_have_one_name_in_a_view() {
        for (window, is_flood, name, other) in [(WINDOW, true, "Full lyrics", "Lyrics"), (vec2(899.0, 600.0), true, "Full lyrics", "Lyrics"), (vec2(640.0, 400.0), true, "Full lyrics", "Lyrics"), (vec2(480.0, 300.0), true, "Full lyrics", "Lyrics"), (WINDOW, false, "Lyrics", "Full lyrics")] {
            let mut test = if is_flood { flood(window) } else { smallest() };
            open_detail(&mut test);
            if window.x < 900.0 || !is_flood {
                let count = settled(&mut test).texts(other).len();
                let menu = choose(&mut test, MORE);
                assert!(menu.containing(name).len() == 1 && menu.texts(other).len() == count, "{window:?}, {is_flood}: the menu");
                key(&mut test, Key::Escape, Modifiers::NONE);
            }
            test.app.open_drawer(Drawer::Text);
            let drawn = settled(&mut test);
            let left = panel(&drawn).left();
            let in_drawer = |text: &str| drawn.texts(text).iter().filter(|text| text.left() > left && text.top() < 60.0).count();
            assert!(in_drawer(name) >= 1 && in_drawer(other) == 0 || window.x < 900.0 && in_drawer(name) >= 1, "{window:?}, {is_flood}: the drawer");
        }
    }

    #[test]
    fn a_text_nav_loses_nothing_whatever_it_shows() {
        let parts = ["home", "search", "playlists", "settings", "library"];
        for shown in 0..32_usize {
            let show: Vec<String> = parts.iter().enumerate().filter(|(i, _)| shown & (1 << i) != 0).map(|(_, part)| format!("\"{part}\"")).collect();
            let show = show.join(", ");
            // The file has to have the settings somewhere.
            let has_settings = shown & 0b1000 != 0;
            let (rows, others) = if has_settings { ("nav", "") } else { ("settings\nnav", "\"44\", ") };
            for height in [30, 60, 100, 300] {
                let design = with_text_nav(rows, &format!("{others}\"{height}\""), &show);
                assert_eq!(missed(|| with(&design, WINDOW)), [""; 0], "{show} in {height}");
            }
        }
    }

    #[test]
    fn a_text_nav_with_mixes_loses_nothing() {
        for show in [
            "\"mixes\", \"settings\"",
            "\"home\", \"playlists\", \"settings\", \"mixes\"",
            "\"home\", \"search\", \"playlists\", \"mixes\", \"settings\", \"library\"",
        ] {
            for height in [30, 60, 100, 150, 300] {
                let design = with_text_nav("nav", &format!("\"{height}\""), show);
                assert_eq!(missed(|| with(&design, WINDOW)), [""; 0], "{show} in {height}");
            }
        }
    }

    /// Where "Playlists", "Mixes" and "Artists" are in the open settings menu.
    fn entries_of_the_library(test: &mut TestApp) -> [Option<f32>; 3] {
        test.app.profile_menu_open = true;
        let drawn = settled(test);
        let menu = only(&drawn, "Sign out").left();
        ["Playlists", "Mixes", "Artists"].map(|label| drawn.texts(label).into_iter().find(|text| (text.left() - menu).abs() < 3.0).map(|text| text.center().y))
    }

    #[test]
    fn glass_and_board_have_no_mixes_entry() {
        for design in [include_str!("../../theme/glass.toml"), BOARD] {
            for width in [1440.0, 899.0, 640.0, 480.0] {
                for in_detail in [false, true] {
                    let mut test = with(design, vec2(width, 900.0));
                    test.app.now_open = in_detail;
                    assert_eq!(entries_of_the_library(&mut test)[1], None, "{width}, {in_detail}");
                }
            }
        }
    }

    #[test]
    fn the_settings_menu_has_the_mixes_where_no_nav_leads_to_them() {
        for (width, in_detail, is_there) in
            [(1440.0, false, false), (700.0, false, false), (639.0, false, true), (480.0, false, true), (1440.0, true, true), (700.0, true, true), (480.0, true, true)]
        {
            let mut test = flood(vec2(width, 600.0));
            test.app.now_open = in_detail;
            let entries = entries_of_the_library(&mut test);
            assert_eq!(entries.map(|entry| entry.is_some()), [is_there; 3], "{width}, {in_detail}");
            if let [Some(playlists), Some(mixes), Some(artists)] = entries {
                assert!((mixes - playlists - 34.0).abs() < 2.0, "not right below at {width}: {playlists}, {mixes}");
                // (a row and the gap: "Playlists" above reaches below the line, so its middle lies lower)
                assert!((artists - mixes - 36.0).abs() < 2.0, "not right below at {width}: {mixes}, {artists}");
            }
        }

        // Where the menu has "Playlists", it has both.
        for (show, are_there) in [("\"mixes\", \"settings\"", [true; 3]), ("\"home\", \"playlists\", \"mixes\", \"settings\"", [false, false, true])] {
            let mut test = with(&with_text_nav("nav", "\"300\"", show), WINDOW);
            assert_eq!(entries_of_the_library(&mut test).map(|entry| entry.is_some()), are_there, "{show}");
        }

        // Only the wide drawing of this one leads to them, and "Playlists" is in both.
        let nav = |name: &str, show: &str| format!("[main.{name}]\nstyle = \"text\"\nshow = [{show}\"home\", \"playlists\", \"settings\"]\n");
        let design = format!(
            "format = 2\nname = \"Two\"\n[main]\nrows = [\"300\", \"1fr\", \"60\"]\nlayout = \"nav\\ncontent\\ncontrols\"\n{}{}\
             [[main.narrow]]\nbelow = 900\nlayout = \"nav-2\\ncontent\\ncontrols\"\n",
            nav("nav", "\"mixes\", "),
            nav("nav-2", ""),
        );
        for (width, is_there) in [(1440.0, false), (700.0, true)] {
            let mut test = with(&design, vec2(width, 900.0));
            assert_eq!(entries_of_the_library(&mut test).map(|entry| entry.is_some()), [false, is_there, true], "{width}");
        }
    }

    #[test]
    fn a_theme_without_the_word_has_it_in_the_menu() {
        // Sidecar as it was, with words that do not know of artists
        let mut test = with(&with_text_nav("nav", "\"300\"", "\"home\", \"playlists\", \"mixes\", \"settings\""), WINDOW);
        test.app.profile_menu_open = true;
        let drawn = settled(&mut test);
        let menu = only(&drawn, "Sign out").left();
        let in_menu = |label: &str| drawn.texts(label).into_iter().find(|text| (text.left() - menu).abs() < 3.0);
        let artists = in_menu("Artists").expect("an entry");
        assert!(artists.top() < in_menu("Sleep timer").unwrap().top(), "above the sleep timer");
        test.click(artists.center());
        assert!(!test.app.profile_menu_open && test.app.wall.is_open && test.app.wall.kind == WallKind::Artists);

        // Glass has them in its library, and Board too while that is in view.
        for (design, width, is_there) in [(include_str!("../../theme/glass.toml"), 1440.0, false), (BOARD, 1440.0, false), (BOARD, 700.0, true)] {
            let mut test = with(design, vec2(width, 900.0));
            assert_eq!(entries_of_the_library(&mut test)[2].is_some(), is_there, "{width}");
        }
    }

    #[test]
    fn the_drawer_can_be_closed_with_the_widest_letters() {
        let mut test = smallest().in_font(largest());
        open_detail(&mut test);
        for what in [Drawer::Queue, Drawer::Jam, Drawer::Text, Drawer::Credits] {
            if what == Drawer::Jam {
                test.app.join_silent_jam();
            }
            test.app.open_drawer(what);
            let drawn = settled(&mut test);
            let left = panel(&drawn).left();
            let close = drawn.texts(icons::X).into_iter().filter(|close| close.top() < 60.0).max_by(|a, b| a.left().total_cmp(&b.left()));
            let close = close.unwrap_or_else(|| panic!("{what:?} has no button to close it"));
            assert!(close.left() > left && close.right() < WINDOW.x, "{what:?}: {close:?}");
            test.click(close.center());
            assert_eq!(test.app.drawer, None, "{what:?}");
        }

        let mut test = smallest().in_font(largest());
        test.app.open_drawer(Drawer::Queue);
        settled(&mut test);
        assert_eq!(test.app.upcoming().len(), 2);
        let heading = only(&settled(&mut test), "Next up");
        test.click(pos2(WINDOW.x - 40.0, heading.center().y));
        assert!(test.app.upcoming().is_empty(), "\"Clear\" is not beside {heading:?}");
    }

    #[test]
    fn what_is_left_out_stays_in_the_window_with_the_widest_letters() {
        for window in [WINDOW, vec2(480.0, 300.0)] {
            let mut test = detailed(SMALLEST, "layout = \"title\"").in_font(largest());
            test.window = window;
            let drawn = settled(&mut test);
            let [more, close] = [MORE, icons::ARROWS_IN_SIMPLE].map(|icon| only(&drawn, icon));
            let all = Rect::from_min_size(Pos2::ZERO, window);
            assert!(all.contains_rect(more) && all.contains_rect(close) && more.right() < close.left(), "{more:?}, {close:?}");
            // egui puts a tooltip in its place only after it was there for a frame.
            test.frame(vec![Event::PointerMoved(more.center())]);
            settled(&mut test);
            test.click(more.center());
            assert!(test.app.rects.menu_open, "{window:?}");
            settled(&mut test);
            test.frame(vec![Event::PointerMoved(more.center() + vec2(-60.0, 90.0))]);
            for _ in 0..60 {
                if settled(&mut test).contains("Credits") {
                    break;
                }
                test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -60.0), modifiers: Modifiers::NONE }]);
            }
            let entry = settled(&mut test).containing("Credits")[0];
            assert!(entry.left() > 0.0 && entry.left() + 20.0 < window.x, "{entry:?}");
            test.click(pos2(entry.left() + 8.0, entry.center().y));
            assert_eq!(test.app.drawer, Some(Drawer::Credits));
            test.app.drawer = None;
            settled(&mut test);
            test.click(close.center());
            assert!(!test.app.now_open);
        }
    }

    #[test]
    fn a_page_beside_the_highest_lines_has_its_room_as_soon_as_the_font_is_there() {
        let rows = "rows = [\"1fr\", \"auto\", \"auto\", \"60\", \"44\"]\nlayout = \"content\\ntitle\\nartist\\ncontrols\\nsettings\"\n\
                    [main.title]\nsize = 100\n[main.artist]\nsize = 60";
        for window in [WINDOW, vec2(960.0, 600.0), vec2(480.0, 300.0)] {
            let design = read(&format!("format = 2\nname = \"High\"\n[main]\n{rows}")).unwrap();
            let start = || {
                let mut test = TestApp::new(window);
                test.pick(design.clone());
                test
            };
            let mut before = start();
            settled(&mut before);
            let low = before.app.rects.places.clone();
            let mut changed = before.in_font(largest());
            let new = start().in_font(largest());
            assert_ne!(changed.app.rects.places, low, "the lines are higher now");
            assert_eq!(changed.app.rects.places, new.app.rects.places, "{window:?}: something kept its old size");
            settled(&mut changed);
            assert_eq!(changed.app.rects.places, new.app.rects.places, "{window:?}: it still moves");

            let least = [(window / 2.0).min(Vec2::splat(240.0)), vec2(42.0, 30.0)];
            for (room, least) in rooms(&changed).into_iter().zip(least) {
                assert!(room.x > least.x - 0.1 && room.y > least.y - 0.1, "{window:?}: {room:?} instead of {least:?}");
            }
        }
    }

    /// The size of the page, and of the play button's `controls`.
    fn rooms(test: &TestApp) -> [Vec2; 2] {
        test.app.rects.needed.map(|rect| rect.unwrap().size())
    }

    #[test]
    fn the_page_gets_its_room_from_rows_that_shrink_together() {
        let mut test = squeezed(vec2(960.0, 600.0));
        settled(&mut test);
        let [page, play] = rooms(&test);
        assert!((240.0..250.0).contains(&page.y), "enough, but not much more: {page:?}");
        let settings = test.app.rects.settings.unwrap();
        assert!((150.0..175.0).contains(&play.y), "both rows gave the same: {play:?}, {settings:?}");

        test.window = vec2(960.0, 900.0);
        settled(&mut test);
        assert_eq!(rooms(&test).map(|room| room.y), [252.0, 300.0], "nothing is smaller than in the file");
        test.window = vec2(300.0, 200.0);
        settled(&mut test);
        assert!((100.0..110.0).contains(&rooms(&test)[0].y), "half of a small window: {:?}", rooms(&test));
    }

    #[test]
    fn sizes_that_a_text_measures_shrink_last() {
        // The size of the title, the height of the bar, and what the title keeps of its own height.
        for (size, bar, keeps_all) in [(100, 60, true), (100, 200, true), (250, 200, false)] {
            let mut test = themed(&format!(
                "rows = [\"1fr\", {bar}, \"auto\"]\npadding = 0\nrow_gap = 0\nlayout = \"content\\nbar\\ntitle\"\n\
                 [main.title]\nsize = {size}\n[main.bar]\nlayout = \"controls settings\""
            ));
            let title = |test: &mut TestApp| settled(test).texts("Song 2").last().map_or(0.0, |text| test.window.y - text.top());
            let own = title(&mut test);
            test.window = vec2(960.0, 400.0);
            let now = title(&mut test);
            let [page, play] = rooms(&test);
            assert!(page.y >= 199.0 && play.y >= 29.0, "{size}, {bar}: {page:?}, {play:?}");
            assert_eq!((now - own).abs() < 1.0, keeps_all, "{size}, {bar}: {now} of {own}");
        }
    }

    #[test]
    fn the_queue_opens_where_a_smaller_drawing_has_room_for_it() {
        for detail in [false, true] {
            let mut test = with(
                &SMALLEST
                    .replace("columns = [\"1fr\"]\nrows = [\"1fr\", \"60\", \"44\"]", "columns = [\"1fr\", \"auto\"]\nrows = [\"1fr\", 450, 450]")
                    .replace("content\ncontrols\nsettings", "content queue\ncontrols controls\nsettings settings"),
                WINDOW,
            );
            test.app.now_open = detail;
            more(&mut test, "Queue");
            assert_eq!((test.app.queue_open, test.app.drawer), if detail { (false, Some(Drawer::Queue)) } else { (true, None) }, "{detail}");
        }
    }

    #[test]
    fn a_page_in_a_group_gets_its_room_too() {
        let mut test = themed(
            "rows = [\"300\", \"1fr\"]\npadding = 0\nrow_gap = 0\nlayout = \"title\\nbody\"\n\
             [main.body]\nlayout = \"content\\nbar\"\nrows = [\"1fr\", \"200\"]\nrow_gap = 0\npadding = 40\n[main.bar]\nlayout = \"controls settings\"",
        );
        test.window = vec2(960.0, 600.0);
        settled(&mut test);
        let [page, play] = rooms(&test);
        assert!((page.y - 240.0).abs() < 0.1, "{page:?}");
        assert!(play.y < 150.0, "the rows in the group shrink as well: {play:?}");
        assert_eq!(page.x, 880.0, "there is enough width, so the padding at the sides stays");
    }

    #[test]
    fn a_drawing_with_enough_room_stays_as_it_is() {
        let mut checked = 0;
        let glass_windows = [(960.0, 600.0), (1080.0, 720.0), (1440.0, 900.0), (1920.0, 1080.0)];
        let board_windows = [(860.0, 640.0), (960.0, 600.0), (1080.0, 720.0), (1440.0, 900.0), (1920.0, 1080.0)];
        for (design, windows) in [(include_str!("../../theme/glass.toml"), &glass_windows[..]), (BOARD, &board_windows[..])] {
            for window in windows {
                for state in 0..8 {
                    let mut test = TestApp::new((*window).into());
                    test.pick(read(design).unwrap());
                    [test.app.now_open, test.app.queue_open, test.app.cfg.sidebar_expanded] = [1, 2, 4].map(|bit| state & bit != 0);
                    settled(&mut test);
                    assert_eq!(test.app.rects.places, test.app.rects.unscaled, "{window:?}, {state}");
                    checked += 1;
                }
            }
        }
        assert_eq!(checked, 72);
    }

    #[test]
    fn the_menu_has_play_if_nothing_else_has() {
        let mut test = detailed(SMALLEST, "layout = \"cover\\nclose\"");
        test.app.loading = Some(2);
        test.app.autoplay = true;
        let drawn = choose(&mut test, MORE);
        assert!(drawn.contains("Pause"), "the detail view has no play button");
        choose(&mut test, "Pause");
        assert!(!test.app.autoplay);

        let mut test = smallest();
        assert!(!choose(&mut test, MORE).contains("Pause"), "the bar has it");
    }

    #[test]
    fn a_button_that_would_be_cut_off_is_offered_elsewhere() {
        for (height, has_close) in [(29, false), (30, true)] {
            let mut test = detailed(SMALLEST, &format!("rows = [\"1fr\", {height}]\npadding = 0\nlayout = \"cover\\nclose\""));
            settled(&mut test);
            assert_eq!(test.app.rects.missing.close, !has_close, "{height}");
        }
    }

    #[test]
    fn play_is_the_last_button_to_go() {
        // The width, and how many of the eight buttons are still beside "…".
        for (width, shown) in [(480.0, 8), (200.0, 3), (90.0, 1), (42.0, 1)] {
            let mut test = themed(&format!(
                "columns = [\"{width}\", \"300\", \"1fr\"]\nrows = [\"1fr\", \"60\"]\ncolumn_gap = 0\nlayout = \"\"\"\ncontent content content\ncontrols song settings\n\"\"\"\n\
                 [main.controls]\nbuttons = {ALL_BUTTONS}\n[main.song]\nlayout = \"cover title\""
            ));
            let drawn = settled(&mut test);
            let play = only(&drawn, icons::PAUSE);
            assert!(play.left() >= 0.0 && play.right() <= width, "{width}: {play:?}");
            let bar = |icon: &str| drawn.texts(icon).into_iter().filter(|place| place.top() > 800.0 && place.right() <= width).count();
            let row = [icons::SKIP_BACK, icons::PAUSE, icons::SKIP_FORWARD, icons::SHUFFLE, icons::REPEAT, icons::HEART, icons::QUEUE, icons::SPEAKER_HIGH];
            assert_eq!(row.map(bar), std::array::from_fn(|i| usize::from(i < shown || shown == 1 && i == 1) - usize::from(shown == 1 && i == 0)), "{width}");
            assert_eq!(drawn.contains(MORE), width == 200.0 || width == 90.0, "{width}");
            if shown == 8 {
                assert!(!choose(&mut test, icons::GEAR).contains("Repeat"));
                continue;
            }
            let menu = if drawn.contains(MORE) {
                let dots = only(&drawn, MORE);
                assert!(dots.left() > play.right() && dots.right() <= width, "{width}: {dots:?}");
                choose(&mut test, MORE)
            } else {
                choose(&mut test, icons::GEAR)
            };
            assert!(["Queue", "Repeat", "Add to Liked Songs"].iter().all(|entry| menu.contains(entry)), "{width}: the last ones are in the menu");
            assert_eq!(menu.contains("Previous"), shown == 1, "{width}: the first one is not, if there is room");
        }
    }

    #[test]
    fn glass_needs_no_extra_menu() {
        for window in [(960.0, 600.0), (1080.0, 720.0), WINDOW.into(), (1920.0, 1080.0)] {
            for state in 0..8 {
                let mut test = TestApp::new(window.into());
                [test.app.now_open, test.app.queue_open, test.app.cfg.sidebar_expanded] = [1, 2, 4].map(|bit| state & bit != 0);
                let drawn = settled(&mut test);
                assert!(!drawn.contains(MORE), "{window:?}, {state}");
                let menu = choose(&mut test, icons::GEAR);
                assert!(!menu.contains("Search") && menu.texts("Playlists").is_empty(), "{window:?}, {state}: more in the settings menu");
            }
        }
    }

    #[test]
    fn escape_closes_the_drawer_before_the_detail_view() {
        let mut test = smallest();
        open_detail(&mut test);
        more(&mut test, "Lyrics");
        assert_eq!((test.app.drawer, test.app.now_open), (Some(Drawer::Text), true));

        test.app.settings_open = true;
        settled(&mut test);
        key(&mut test, Key::Escape, Modifiers::NONE);
        assert_eq!((test.app.settings_open, test.app.drawer), (false, Some(Drawer::Text)), "the settings lie above");
        assert!(test.app.now_open);

        key(&mut test, Key::Escape, Modifiers::NONE);
        assert_eq!((test.app.drawer, test.app.now_open), (None, true));

        choose(&mut test, MORE);
        let drawn = key(&mut test, Key::Escape, Modifiers::NONE);
        assert!(!drawn.contains("Credits") && test.app.now_open, "the menu goes first");

        key(&mut test, Key::Escape, Modifiers::NONE);
        assert!(!test.app.now_open);
    }

    #[test]
    fn escape_closes_the_settings_menu_before_what_is_under_it() {
        let mut test = detailed(SMALLEST, "layout = \"controls settings\"");
        test.app.open_drawer(Drawer::Queue);
        settled(&mut test);
        test.app.profile_menu_open = true;
        assert!(settled(&mut test).contains("Sign out"));

        let drawn = key(&mut test, Key::Escape, Modifiers::NONE);
        assert!(!drawn.contains("Sign out"));
        assert_eq!((test.app.drawer, test.app.now_open), (Some(Drawer::Queue), true));

        key(&mut test, Key::Escape, Modifiers::NONE);
        assert_eq!((test.app.drawer, test.app.now_open), (None, true));
        choose(&mut test, icons::GEAR);
        key(&mut test, Key::Escape, Modifiers::NONE);
        assert!(test.app.now_open && !test.app.profile_menu_open);
        key(&mut test, Key::Escape, Modifiers::NONE);
        assert!(!test.app.now_open);
    }

    #[test]
    fn escape_closes_only_the_dialog_over_the_detail_view() {
        for set in [|test: &mut TestApp| test.app.settings_open = true, |test: &mut TestApp| test.app.dialog = Some(Dialog::Delete { uuid: "Morning".into(), title: "Morning".into() })] {
            let mut test = glass();
            test.app.now_open = true;
            set(&mut test);
            settled(&mut test);
            key(&mut test, Key::Escape, Modifiers::NONE);
            assert!(!test.app.settings_open && test.app.dialog.is_none());
            assert!(test.app.now_open);
        }
    }

    /// The layer of what has the keyboard after another press of Tab.
    fn tab(test: &mut TestApp) -> Option<LayerId> {
        key(test, Key::Tab, Modifiers::NONE);
        let id = test.ctx.memory(|memory| memory.focused())?;
        Some(test.ctx.read_response(id).unwrap().layer_id)
    }

    #[test]
    fn the_keyboard_stays_in_the_open_drawer() {
        let drawer = LayerId::new(Order::Middle, Id::new("drawer_area"));
        for what in [Drawer::Queue, Drawer::Credits, Drawer::Text] {
            let mut test = with(BOARD, WINDOW);
            assert_eq!(tab(&mut test).map(|layer| layer.order), Some(Order::Background), "{what:?}");
            test.app.open_drawer(what);
            settled(&mut test);
            let before = (test.app.now_open, test.app.view, test.app.queue_open);
            key(&mut test, Key::Enter, Modifiers::NONE);
            assert_eq!(test.app.drawer, Some(what), "what had the keyboard lies under the drawer");
            for press in 0..12 {
                assert_eq!(tab(&mut test), Some(drawer), "{what:?}, {press}");
            }
            assert!(before == (test.app.now_open, test.app.view, test.app.queue_open), "{what:?}");

            key(&mut test, Key::Escape, Modifiers::NONE);
            assert_eq!(test.app.drawer, None);
            assert_eq!(tab(&mut test).map(|layer| layer.order), Some(Order::Background), "{what:?}: closed");
        }
    }

    #[test]
    fn what_lies_above_the_drawer_has_the_keyboard() {
        type Open = fn(&mut TestApp);
        let above: [(&str, Open, bool); 3] = [
            ("settings", |test| test.app.settings_open = true, true),
            ("dialog", |test| test.app.dialog = Some(Dialog::Delete { uuid: "Morning".into(), title: "Morning".into() }), true),
            ("settings menu", |test| test.app.profile_menu_open = true, false),
        ];
        for (name, open, is_alone) in above {
            let mut test = smallest();
            test.app.open_drawer(Drawer::Queue);
            settled(&mut test);
            open(&mut test);
            settled(&mut test);
            let layers: Vec<Order> = (0..30).filter_map(|_| tab(&mut test)).map(|layer| layer.order).collect();
            assert!(layers.contains(&Order::Foreground), "{name}: {layers:?}");
            assert_eq!(!layers.contains(&Order::Middle), is_alone, "{name}: {layers:?}");
            assert!(!layers.contains(&Order::Background), "{name}: {layers:?}");
            assert_eq!(test.app.drawer, Some(Drawer::Queue), "{name}");
        }
    }

    #[test]
    fn a_search_can_be_typed_at_once_with_the_drawer_open() {
        type Find = fn(&mut TestApp);
        let ways: [(&str, Find); 3] = [
            ("Ctrl + F", |test| {
                key(test, Key::F, Modifiers::COMMAND);
            }),
            ("/", |test| {
                key(test, Key::Slash, Modifiers::NONE);
            }),
            ("the settings menu", |test| {
                test.app.profile_menu_open = true;
                choose(test, "Search");
            }),
        ];
        let mut tried = 0;
        for (theme, start) in [("Glass", glass as fn() -> TestApp), ("Board", || with(BOARD, WINDOW)), ("smallest", smallest)] {
            for what in [Drawer::Jam, Drawer::Queue] {
                for detail in [false, true] {
                    // Only a theme without a field has the entry.
                    for (way, find) in &ways[..if theme == "smallest" { 3 } else { 2 }] {
                        let case = format!("{way} in {theme} over {what:?}, detail view: {detail}");
                        let mut test = start();
                        test.app.now_open = detail;
                        test.app.open_drawer(what);
                        settled(&mut test);
                        assert_eq!(test.app.drawer, Some(what), "{case}");
                        find(&mut test);
                        test.frame(vec![Event::Text("neon".into())]);
                        assert_eq!((test.app.search_query.as_str(), test.app.drawer), ("neon", None), "{case}");
                        tried += 1;
                    }
                }
            }
        }
        assert_eq!(tried, 28);
    }

    #[test]
    fn escape_closes_a_context_menu_and_nothing_under_it() {
        let mut test = smallest();
        let on_wall = |test: &mut TestApp| {
            test.app.open_wall(WallKind::Playlists);
            for _ in 0..4 {
                settled(test);
            }
            settled(test).texts("Evening").last().unwrap().center()
        };
        let tile = on_wall(&mut test);
        test.press(tile, PointerButton::Secondary);
        assert!(settled(&mut test).contains("Edit details"));
        let drawn = key(&mut test, Key::Escape, Modifiers::NONE);
        assert!(!drawn.contains("Edit details") && test.app.wall.is_open);
        key(&mut test, Key::Escape, Modifiers::NONE);
        assert!(!test.app.wall.is_open);

        let tile = on_wall(&mut test);
        test.press(tile, PointerButton::Secondary);
        settled(&mut test);
        test.app.close_wall();
        test.app.playlists.clear();
        settled(&mut test);
        test.app.open_drawer(Drawer::Queue);
        settled(&mut test);
        key(&mut test, Key::Escape, Modifiers::NONE);
        assert_eq!(test.app.drawer, None, "a menu that went away with its playlist closes nothing");
    }

    #[test]
    fn tooltips_show_above_the_drawer() {
        let mut test = smallest();
        test.app.join_silent_jam();
        test.app.open_drawer(Drawer::Jam);
        let copy = settled(&mut test).texts(icons::COPY)[0].center();
        test.frame(vec![Event::PointerMoved(copy)]);
        let drawn = (0..20).map(|_| test.frame(vec![])).last().unwrap();
        let tooltip = only(&drawn, "Copy the code");
        assert_eq!(drawn.containing("").last(), Some(&tooltip), "nothing is painted over it");
    }

    #[test]
    fn the_drawer_is_gone_after_the_winamp_look() {
        let mut test = smallest();
        test.app.open_drawer(Drawer::Queue);
        assert!(settled(&mut test).contains("Next up"));
        test.app.enter_winamp(&test.ctx);
        settled(&mut test);
        test.app.leave_winamp(&test.ctx, false);
        for frame in 0..4 {
            assert!(!test.frame(vec![]).contains("Next up"), "{frame}");
        }
    }

    #[test]
    fn keys_do_nothing_while_typing() {
        let mut test = smallest();
        settings_menu(&mut test, "Search");
        test.frame(vec![
            Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
            Event::Text("f".into()),
        ]);
        settled(&mut test);
        assert_eq!((test.app.search_query.as_str(), test.app.now_open), ("f", false));
        key(&mut test, Key::Comma, Modifiers::COMMAND);
        assert!(!test.app.settings_open);

        let mut test = glass();
        key(&mut test, Key::F, Modifiers::NONE);
        assert!(test.app.now_open, "nobody types");
        key(&mut test, Key::F, Modifiers::NONE);
        assert!(!test.app.now_open);
    }

    #[test]
    fn a_song_is_needed_for_the_detail_view() {
        let mut test = glass();
        test.app.current = None;
        key(&mut test, Key::F, Modifiers::NONE);
        assert!(!test.app.now_open, "it would open with the next song");
    }

    #[test]
    fn keys_leave_what_is_under_a_dialog_alone() {
        for set in [|test: &mut TestApp| test.app.settings_open = true, |test: &mut TestApp| test.app.dialog = Some(Dialog::Delete { uuid: "Morning".into(), title: "Morning".into() })] {
            let mut test = glass();
            set(&mut test);
            settled(&mut test);
            key(&mut test, Key::F, Modifiers::NONE);
            assert!(!test.app.now_open);

            for (find, modifiers) in [(Key::F, Modifiers::COMMAND), (Key::Slash, Modifiers::NONE)] {
                let mut test = smallest();
                test.app.now_open = true;
                set(&mut test);
                settled(&mut test);
                key(&mut test, find, modifiers);
                assert!(test.app.now_open && test.app.view != Page::Search, "{find:?}");
                (test.app.settings_open, test.app.dialog) = (false, None);
                settled(&mut test);
                assert!(test.app.now_open && test.app.view != Page::Search, "{find:?}, once it is closed");
            }
        }
        let mut test = glass();
        test.app.enter_winamp(&test.ctx);
        key(&mut test, Key::F, Modifiers::NONE);
        key(&mut test, Key::Comma, Modifiers::COMMAND);
        assert!(!test.app.now_open && !test.app.settings_open);
    }

    fn panel(drawn: &Drawn) -> Rect {
        let height = |shape: &Shape| if let Shape::Rect(shape) = shape { Some(shape.rect).filter(|rect| rect.left() > 0.0 || rect.width() <= 360.0) } else { None };
        drawn.shapes.iter().filter_map(|clipped| height(&clipped.shape)).rfind(|rect| rect.height() >= drawn.window.y).unwrap()
    }

    #[test]
    fn the_drawer_slides_in_from_the_right() {
        for (window, width) in [(WINDOW, 360.0), (vec2(300.0, 400.0), 300.0)] {
            let mut test = with(SMALLEST, window);
            test.app.open_drawer(Drawer::Queue);
            let places: Vec<Rect> = (0..5).map(|_| test.frame(vec![])).filter(|drawn| drawn.contains("Next up")).map(|drawn| panel(&drawn)).collect();
            assert!(places[0].left() > window.x - width && places[0].left() < window.x, "{places:?}");
            assert_eq!(*places.last().unwrap(), Rect::from_min_size(pos2(window.x - width, 0.0), vec2(width, window.y)));
        }
    }

    #[test]
    fn the_drawer_closes_with_its_button_and_a_click_beside_it() {
        for what in [Drawer::Queue, Drawer::Jam, Drawer::Text, Drawer::Credits] {
            let mut test = smallest();
            test.app.open_drawer(what);
            let close = settled(&mut test).texts(icons::X)[0].center();
            assert!(close.x > WINDOW.x - 60.0 && close.y < 60.0, "{what:?}: {close:?}");
            test.click(pos2(WINDOW.x - 180.0, 890.0));
            assert_eq!(test.app.drawer, Some(what), "a click inside");
            test.click(close);
            assert_eq!(test.app.drawer, None, "{what:?}");
            assert!(!test.app.queue_open);

            test.app.open_drawer(what);
            settled(&mut test);
            test.click(pos2(WINDOW.x - 380.0, 400.0));
            assert_eq!(test.app.drawer, None, "{what:?}, beside");
        }
    }

    #[test]
    fn nothing_under_the_drawer_takes_the_mouse() {
        let bar = "columns = [\"1fr\"]\nrows = [\"1fr\", \"88\", \"44\"]\nlayout = \"\"\"\ncontent\nbar\nsettings\n\"\"\"\n\
                   [main.bar]\nclick = \"detail\"\ndrag = \"seek\"\ncolumns = [\"300\", \"1fr\"]\nlayout = \"controls time\"";
        let empty = pos2(700.0, 800.0);
        for (from, stays) in [(empty, false), (pos2(1300.0, 800.0), true)] {
            let mut test = themed(bar);
            test.app.open_drawer(Drawer::Text);
            settled(&mut test);
            test.frame(vec![Event::PointerMoved(from)]);
            press(&mut test, from, true);
            for step in 1..4 {
                test.frame(vec![Event::PointerMoved(from - vec2(50.0 * step as f32, 0.0))]);
                assert!(!test.app.scrubbing, "{from:?}");
            }
            press(&mut test, from - vec2(150.0, 0.0), false);
            settled(&mut test);
            assert_eq!((test.app.position, test.app.now_open), (100.0, false), "{from:?}");

            test.app.open_drawer(Drawer::Text);
            settled(&mut test);
            test.click(from);
            assert_eq!((test.app.position, test.app.now_open), (100.0, false), "{from:?}");
            assert_eq!(test.app.drawer.is_some(), stays, "{from:?}");
        }
        let mut test = themed(bar);
        test.click(empty);
        assert!(test.app.now_open, "without the drawer it is a click on the bar");
    }

    #[test]
    fn what_is_opened_in_the_drawer_can_be_seen() {
        let mut test = smallest();
        open_detail(&mut test);
        test.app.open_drawer(Drawer::Credits);
        choose(&mut test, "Clara");
        assert!(test.app.view == Page::Artist && !test.app.now_open);
        assert_eq!(test.app.drawer, None);
    }

    #[test]
    fn the_drawer_with_lyrics_goes_with_the_song() {
        for (what, stays) in [(Drawer::Text, false), (Drawer::Credits, false), (Drawer::Queue, true)] {
            let mut test = smallest();
            test.app.open_drawer(what);
            settled(&mut test);
            test.app.current = None;
            settled(&mut test);
            assert_eq!(test.app.drawer.is_some(), stays, "{what:?}");
        }
    }

    #[test]
    fn without_nav_the_settings_menu_opens_the_wall() {
        for (design, window) in [(SMALLEST, WINDOW), (BOARD, vec2(860.0, 640.0))] {
            let mut test = with(design, window);
            settings_menu(&mut test, "Playlists");
            assert!(test.app.wall.is_open && !test.app.profile_menu_open, "{window:?}");
            settings_menu(&mut test, "Playlists");
            assert!(test.app.wall.is_open, "it opens the wall and never closes it");

            open_detail(&mut test);
            test.app.profile_menu_open = true;
            choose(&mut test, "Playlists");
            assert!(test.app.wall.is_open && !test.app.now_open, "{window:?}, from the detail view");
        }

        let mut test = with(BOARD, vec2(960.0, 640.0));
        assert!(choose(&mut test, icons::GEAR).texts("Playlists").is_empty(), "it is in the theme there");
    }

    #[test]
    fn the_queue_opens_in_the_main_view_if_that_has_room_for_it() {
        // The view, the window's height, and whether the queue has a place there.
        for (detail, height, has_place) in [(false, 900.0, true), (true, 900.0, false), (false, 200.0, false), (true, 200.0, false)] {
            let mut test = with(BOARD, vec2(1440.0, height));
            test.app.now_open = detail;
            choose(&mut test, icons::QUEUE);
            assert_eq!((test.app.queue_open, test.app.drawer), if has_place { (true, None) } else { (false, Some(Drawer::Queue)) }, "{detail}, {height}");
        }
    }

    /// [`BOARD`] with a queue in its detail view, but only in wide windows.
    fn with_queue_in_wide_detail() -> String {
        let layout = "head      cover\ntitle     cover\nfacts     cover\nlyrics    cover\ntransport transport\n";
        let columns = "columns = [\"1fr\", \"clamp(200, 42%, 76vh)\"]";
        let with_queue = layout.replace(" cover", " cover queue").replace("transport transport", "transport transport transport");
        let narrow = format!("[[detail.narrow]]\nbelow = 900\n{columns}\nlayout = \"\"\"\n{layout}\"\"\"\n\n[detail.head]");
        let (main, detail) = BOARD.split_once("[detail]").unwrap();
        assert!(detail.contains(layout) && detail.contains(columns));
        let detail = detail.replacen(layout, &with_queue, 1).replacen(columns, "columns = [\"1fr\", \"clamp(200, 42%, 76vh)\", \"auto\"]", 1);
        format!("{main}[detail]{}", detail.replacen("[detail.head]", &narrow, 1))
    }

    #[test]
    fn the_queue_opens_where_the_detail_view_can_show_it() {
        let in_wide = with_queue_in_wide_detail();
        for (design, window, was_open) in [BOARD, &in_wide].into_iter().flat_map(|design| WINDOWS.into_iter().flat_map(move |window| [(design, window, false), (design, window, true)])) {
            let has_place = design != BOARD && window.x >= 900.0;
            let opened = |test: &TestApp| (test.app.queue_open, test.app.drawer);
            let shown = || {
                let mut test = with(design, window);
                (test.app.now_open, test.app.queue_open) = (true, was_open);
                settled(&mut test);
                test
            };
            let what = format!("{window:?}, has a place: {has_place}, was open: {was_open}");

            let mut test = shown();
            more(&mut test, "Queue");
            assert_eq!(opened(&test), if has_place { (!was_open, None) } else { (was_open, Some(Drawer::Queue)) }, "{what}");
            if !has_place {
                assert_eq!(settled(&mut test).texts("Next up").len(), 1, "{what}");
                test.click(pos2(30.0, window.y - 30.0));
                assert_eq!(opened(&test), (was_open, None), "{what}, a second press");
            }

            let mut test = shown();
            test.app.join_silent_jam();
            settings_menu(&mut test, if has_place { "Jam" } else { "Open the jam" });
            assert_eq!(opened(&test), if has_place { (true, None) } else { (was_open, Some(Drawer::Jam)) }, "{what}");
            assert!(test.app.jam_tab, "{what}");
        }
    }

    #[test]
    fn a_queue_that_only_the_detail_view_has_opens_there() {
        let with_both = with_queue_in_wide_detail();
        let design = format!("{}[detail]{}", SMALLEST.split_once("[detail]").unwrap().0, with_both.split_once("[detail]").unwrap().1);
        for (in_detail, was_open) in [(true, false), (true, true), (false, false), (false, true)] {
            let mut test = with(&design, WINDOW);
            (test.app.now_open, test.app.queue_open) = (in_detail, was_open);
            settled(&mut test);
            more(&mut test, "Queue");
            assert_eq!((test.app.queue_open, test.app.drawer), if in_detail { (!was_open, None) } else { (was_open, Some(Drawer::Queue)) });
            let is_shown = !in_detail || !was_open;
            assert_eq!(settled(&mut test).texts("Next up").len(), usize::from(is_shown), "{in_detail}, {was_open}");
        }
    }

    #[test]
    fn after_a_scroll_a_click_in_the_drawer_is_for_the_song() {
        for scrolls in [false, true] {
            let mut test = with(BOARD, vec2(560.0, 600.0));
            test.app.queue = (1..=40).map(song).collect();
            test.app.now_open = true;
            settled(&mut test);
            let button = in_element(&mut test, "controls", icons::QUEUE).unwrap();
            test.click(button);
            settled(&mut test);
            assert_eq!(test.app.drawer, Some(Drawer::Queue));
            let before = test.app.queue_index;
            if scrolls {
                test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -200.0), modifiers: Modifiers::NONE }]);
                settled(&mut test);
            }
            test.click(button);
            settled(&mut test);
            assert_eq!((test.app.drawer.is_some(), test.app.queue_index != before), (scrolls, scrolls));
            assert_eq!(test.app.queue.len(), 40);
        }
    }

    /// As a touch screen does it: there is no pointer before and after.
    fn tap(test: &mut TestApp, at: Pos2) {
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(at), button(true)]);
        test.frame(vec![button(false), Event::PointerGone]);
        settled(test);
    }

    #[test]
    fn a_second_tap_on_the_queue_button_closes_the_drawer_too() {
        let mut test = glass();
        test.app.queue = (1..=40).map(song).collect();
        test.app.now_open = true;
        let button = settled(&mut test).texts(icons::QUEUE).last().unwrap().center();
        let playing = test.app.queue_index;
        for drawer in [Some(Drawer::Queue), None, Some(Drawer::Queue)] {
            tap(&mut test, button);
            assert_eq!((test.app.drawer, test.app.queue.len(), test.app.queue_index), (drawer, 40, playing));
        }
        let other = only(&settled(&mut test), "Song 6").center();
        tap(&mut test, other);
        assert_eq!((test.app.drawer, test.app.queue.len(), test.app.queue_index), (Some(Drawer::Queue), 40, 5));
    }

    #[test]
    fn a_second_press_on_the_queue_button_closes_the_drawer() {
        let mut test = with(BOARD, WINDOW);
        test.app.now_open = true;
        settled(&mut test);
        let button = in_element(&mut test, "controls", icons::QUEUE).unwrap();
        for drawer in [Some(Drawer::Queue), None, Some(Drawer::Queue)] {
            test.click(button);
            settled(&mut test);
            assert_eq!((test.app.queue_open, test.app.drawer, test.app.now_open), (false, drawer, true));
        }
    }

    #[test]
    fn the_queue_opens_in_the_view_that_comes() {
        for opens in [true, false] {
            let mut test = with(BOARD, WINDOW);
            test.app.now_open = !opens;
            settled(&mut test);
            test.app.now_open = opens;
            for want in [super::super::Want::Queue, super::super::Want::Jam] {
                (test.app.queue_open, test.app.drawer) = (false, None);
                test.app.wants.push(want);
                test.app.carry_out_wants();
                assert_eq!((test.app.queue_open, test.app.drawer.is_some()), (!opens, opens));
            }
        }
    }

    #[test]
    fn the_keyboard_opens_the_queue_where_the_detail_view_can_show_it() {
        let mut test = with(BOARD, WINDOW);
        test.app.now_open = true;
        settled(&mut test);
        let button = in_element(&mut test, "controls", icons::QUEUE).unwrap();
        let is_there = (0..100).any(|_| {
            key(&mut test, Key::Tab, Modifiers::NONE);
            let focus = test.ctx.memory(|memory| memory.focused());
            focus.and_then(|id| test.ctx.read_response(id)).is_some_and(|resp| resp.rect.contains(button) && resp.rect.width() < 60.0)
        });
        assert!(is_there);
        key(&mut test, Key::Enter, Modifiers::NONE);
        assert_eq!((test.app.queue_open, test.app.drawer), (false, Some(Drawer::Queue)));
    }

    #[test]
    fn the_queue_of_glass_opens_in_the_main_view_and_in_a_drawer_over_the_detail_view() {
        let of_format_1 = crate::theme::old::parse("midnight", include_str!("../../../examples/themes/midnight.toml")).unwrap();
        for design in [Design::clone(crate::theme::read::glass()), Design::with_old_colors(of_format_1)] {
            for was_open in [false, true] {
                let mut test = TestApp::new(WINDOW);
                test.pick(design.clone());
                test.app.queue = (1..=40).map(song).collect();
                test.app.queue_open = was_open;
                for is_open in [!was_open, was_open] {
                    choose(&mut test, icons::QUEUE);
                    assert_eq!((test.app.queue_open, test.app.drawer), (is_open, None));
                }
                test.app.now_open = true;
                let button = settled(&mut test).texts(icons::QUEUE).last().unwrap().center();
                let playing = test.app.queue_index;
                // The drawer covers the button with a song.
                for drawer in [Some(Drawer::Queue), None, Some(Drawer::Queue)] {
                    test.click(button);
                    settled(&mut test);
                    assert_eq!((test.app.queue.len(), test.app.queue_index), (40, playing));
                    assert_eq!((test.app.queue_open, test.app.drawer, test.app.now_open), (was_open, drawer, true));
                }
            }
        }
    }

    #[test]
    fn what_the_main_view_has_is_not_missing_in_the_detail_view() {
        for (width, has_library) in [(1440.0, true), (860.0, false)] {
            let mut test = detailed(BOARD, "layout = \"controls settings\"");
            test.window.x = width;
            for detail in [true, false] {
                test.app.now_open = detail;
                let menu = choose(&mut test, icons::GEAR);
                assert_eq!(menu.texts("Playlists").is_empty(), has_library, "{width}, {detail}");
                assert!(!menu.contains("Search"), "{width}, {detail}");
                key(&mut test, Key::Escape, Modifiers::NONE);
                test.app.profile_menu_open = false;
            }
        }
    }

    #[test]
    fn lyrics_are_missing_if_the_detail_view_does_not_have_them() {
        let main = BOARD
            .replacen("rows = [\"184\", \"1fr\"]", "rows = [\"184\", \"1fr\", \"160\"]", 1)
            .replacen("page   queue  nav\n", "page   queue  nav\nlyrics-2 lyrics-2 lyrics-2\n", 1)
            .replacen("page   queue\n", "page   queue\nlyrics-2 lyrics-2\n", 1)
            .replacen("[main.status]", "[main.lyrics-2]\nstyle = \"column\"\n[main.status]", 1);
        for in_detail in [true, false] {
            let shown = |detail: &str| {
                let mut test = detailed(&main, detail);
                test.app.now_open = in_detail;
                assert_eq!(settled(&mut test).contains("Beta"), !in_detail || detail.contains("lyrics"));
                test
            };
            let mut test = shown("layout = \"controls\"");
            assert!(more(&mut test, "Lyrics").contains("Beta"));
            assert_eq!((test.app.drawer, test.app.now_open), (Some(Drawer::Text), in_detail));

            let test = shown("rows = [\"40\", \"1fr\", \"60\"]\nlayout = \"\"\"\ntabs\nlyrics\ncontrols\n\"\"\"");
            assert_eq!(test.app.rects.missing.of_the_views(), [false, false, false, true, false, false], "{in_detail}, only the queue");
        }
    }

    #[test]
    fn a_view_is_judged_alike_whether_it_is_shown_or_not() {
        let glass = include_str!("../../theme/glass.toml");
        let wide_title = BOARD.replacen("columns = [\"184\", \"1fr\"]", "columns = [\"184\", \"auto\"]", 1).replacen("size = \"fit\"", "size = 90", 1);
        for design in [glass, BOARD, SMALLEST, &wide_title] {
            for (width, height) in [(1440.0, 900.0), (960.0, 600.0), (860.0, 640.0), (640.0, 420.0), (480.0, 300.0), (300.0, 200.0)] {
                let judged = [false, true].map(|detail| {
                    let mut test = with(design, vec2(width, height));
                    test.app.now_open = detail;
                    settled(&mut test);
                    test.app.rects.missing.of_the_views()
                });
                assert_eq!(judged[0], judged[1], "{width} x {height} in\n{design}");
            }
        }
    }

    #[test]
    fn a_view_that_is_not_shown_takes_no_room_in_the_font_texture() {
        let used = |size: u32| {
            let title = format!("[main.title]\nsize = {size}\n");
            let design = SMALLEST.replacen("columns = [\"1fr\"]", "columns = [\"1fr\", \"auto\"]", 1);
            let design = design.replacen("content\ncontrols\nsettings\n", "content title\ncontrols controls\nsettings settings\n", 1).replacen("[detail]", &format!("{title}[detail]"), 1);
            let mut test = TestApp::new(WINDOW);
            test.app.now_open = true;
            test.pick(read(&design).unwrap());
            settled(&mut test);
            super::super::font_texture::used_rows(&test.ctx)
        };
        assert_eq!(used(90), used(12));
    }

    #[test]
    fn tabs_can_open_the_drawer() {
        let mut test = detailed(BOARD, "rows = [\"40\", \"1fr\", \"60\"]\nlayout = \"\"\"\ntabs\nlyrics\ncontrols\n\"\"\"\n[detail.tabs]\nstyle = \"drawer\"");
        assert!(settled(&mut test).contains("Beta") && !settled(&mut test).contains("Clara"));
        let drawn = choose(&mut test, "Credits");
        assert_eq!(test.app.drawer, Some(Drawer::Credits));
        assert!(drawn.contains("Clara") && drawn.contains("Beta"), "the column stays");
        assert!(test.app.now_tab == NowTab::Lyrics);
        key(&mut test, Key::Escape, Modifiers::NONE);
        choose(&mut test, "Lyrics");
        assert_eq!(test.app.drawer, Some(Drawer::Text));
    }

    #[test]
    fn a_theme_without_a_switch_shows_lyrics_whatever_was_chosen_before() {
        let mut test = detailed(BOARD, "layout = \"lyrics\"");
        test.app.now_tab = NowTab::Credits;
        assert!(settled(&mut test).contains("Beta"));
        let mut test = detailed(BOARD, "rows = [\"40\", \"1fr\"]\nlayout = \"\"\"\ntabs\nlyrics\n\"\"\"");
        test.app.now_tab = NowTab::Credits;
        assert!(settled(&mut test).contains("Clara"));
    }

    #[test]
    fn a_detail_view_without_controls_has_the_menu_in_its_corner() {
        let mut test = detailed(SMALLEST, "layout = \"title\"");
        let drawn = settled(&mut test);
        assert!(only(&drawn, MORE).right() < only(&drawn, icons::ARROWS_IN_SIMPLE).left());
        assert!(more(&mut test, "Credits").contains("Clara"));

        let mut test = detailed(SMALLEST, "layout = \"title settings\"");
        assert!(!settled(&mut test).contains(MORE));
        assert!(settings_menu(&mut test, "Credits").contains("Clara"), "the settings menu can have it as well");
        assert!(!test.app.profile_menu_open);
    }

    #[test]
    fn the_button_to_close_makes_way_for_what_is_in_the_corner() {
        let mut test = detailed(SMALLEST, "columns = [\"1fr\", \"44\"]\nrows = [\"44\", \"1fr\"]\nlayout = \"\"\"\n. settings\ncontrols controls\n\"\"\"");
        let drawn = settled(&mut test);
        let (close, settings) = (only(&drawn, icons::ARROWS_IN_SIMPLE), only(&drawn, icons::GEAR));
        assert!(close.right() < settings.left() && close.top() < 60.0, "{close:?}, {settings:?}");
        test.click(settings.center());
        assert!(test.app.profile_menu_open);
        test.click(close.center());
        assert!(!test.app.now_open);
    }

    #[test]
    fn the_search_page_has_a_field_only_if_the_view_has_none() {
        for (design, fields) in [(SMALLEST, 1), (BOARD, 1)] {
            let mut test = with(design, WINDOW);
            test.app.view = Page::Search;
            assert_eq!(settled(&mut test).texts(icons::MAGNIFYING_GLASS).len(), fields);
        }
        let mut test = detailed(BOARD, "layout = \"controls\"");
        key(&mut test, Key::F, Modifiers::COMMAND);
        test.frame(vec![Event::Text("neon".into())]);
        assert!(!test.app.now_open);
        assert_eq!(test.app.search_query, "neon", "it goes to the field of the main view");
    }

    #[test]
    fn what_a_nav_leaves_out_is_missing() {
        let missing = |rows: &str, heights: &str, show: &str, window: Vec2| {
            let test = with(&with_text_nav(rows, heights, show), window);
            let missing = &test.app.rects.missing;
            (missing.nav, missing.settings, missing.settings_in_nav)
        };
        for (show, is_missing) in [
            ("\"home\", \"search\", \"playlists\", \"settings\", \"library\"", false),
            ("\"home\", \"playlists\"", false),
            ("\"home\", \"library\"", true),
            ("\"playlists\", \"library\"", true),
            ("", true),
        ] {
            assert_eq!(missing("settings\nnav", "\"44\", \"300\"", show, WINDOW), (is_missing, false, false), "{show}");
        }
        assert_eq!(missing("nav", "\"300\"", "\"home\", \"settings\"", WINDOW), (true, true, true));
        // Without room for them, the settings are in the "…" menu.
        for (rows, heights, show) in [("nav", "\"30\"", "\"settings\""), ("settings\nnav", "\"2\", \"300\"", "\"home\"")] {
            let mut test = with(&with_text_nav(rows, heights, show), WINDOW);
            assert!(test.app.rects.missing.settings && !test.app.rects.missing.settings_in_nav, "{rows}");
            assert!(more(&mut test, "Settings").contains("Sign out"), "{rows}");
        }
    }

    #[test]
    fn a_library_without_a_settings_button_beside_it_has_one() {
        let design = SMALLEST.replacen("\nsettings\n", "\nnav\n", 1).replace("\"60\", \"44\"", "\"60\", \"300\"");
        for is_open in [false, true] {
            let mut test = with(&design, WINDOW);
            test.app.cfg.sidebar_expanded = is_open;
            settings_menu(&mut test, "Join a jam");
            assert!(matches!(test.app.dialog, Some(Dialog::JamJoin { .. })), "{is_open}");
        }
    }

    #[test]
    fn a_small_window_scrolls_the_menus() {
        for window in [vec2(480.0, 300.0), vec2(300.0, 200.0)] {
            for button in [MORE, icons::GEAR] {
                let mut test = with(SMALLEST, window);
                let drawn = choose(&mut test, button);
                let last = if button == MORE { "Song" } else { "Sign out" };
                assert!(!drawn.contains(last), "{window:?}: it does not fit");
                test.frame(vec![Event::PointerMoved((window / 2.0).to_pos2())]);
                let place = settled(&mut test).containing(if button == MORE { "Previous" } else { "Playlists" })[0].center();
                test.frame(vec![Event::PointerMoved(place)]);
                test.frame(vec![Event::MouseWheel { unit: eframe::egui::MouseWheelUnit::Point, delta: vec2(0.0, -2000.0), modifiers: Modifiers::NONE }]);
                for _ in 0..10 {
                    settled(&mut test);
                }
                let drawn = settled(&mut test);
                let end = drawn.containing(last)[0];
                assert!(Rect::from_min_size(Pos2::ZERO, window).contains_rect(end), "{window:?}: {end:?}");
            }
        }
    }

    #[test]
    fn a_menu_that_is_there_anyway_has_all_entries() {
        let mut test = TestApp::new(vec2(480.0, 300.0));
        open_detail(&mut test);
        assert!(only(&settled(&mut test), MORE).left() > 400.0, "beside the buttons that do not fit");
        let menu = choose(&mut test, MORE);
        assert!(["Lyrics", "Queue"].iter().all(|entry| menu.contains(entry)));
    }

    #[test]
    fn the_menu_goes_on_with_the_next_song() {
        let mut test = smallest();
        choose(&mut test, MORE);
        test.app.current = Some(song(3));
        choose(&mut test, "Add to Liked Songs");
        assert!(test.app.liked_ids.contains(&3) && !test.app.liked_ids.contains(&2));
    }
}
