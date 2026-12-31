//! The way around in words: a `nav` with `style = "text"`.

use std::ops::Range;

use eframe::egui::{self, pos2, vec2, FontId, Rect, Response, Sense, Stroke, Ui, UiBuilder, Vec2};

use super::{Want, WallKind};
use crate::app::{allocate_for, playlist_menu, App, PlAction, View};
use crate::theme::parts::NavPart;
use crate::theme::{look, popup_look, with_look};
use crate::ui::{self, pointer_on_hover};

/// Without its padding, in a column that is as wide as it needs.
pub const WIDTH: f32 = 190.0;
const TEXT: f32 = 16.0;
const ROW: f32 = 36.0;
/// Before the names of the playlists.
const GAP: f32 = 18.0;
/// So many playlists can be seen at least before all of the `nav` scrolls.
const LEAST_LISTED: usize = 5;
/// The dot for news: how wide it is with the gap before it, and without.
const DOT: Vec2 = vec2(16.0, 8.0);
/// Any of the words can still be told from the others.
const LEAST_WIDTH: f32 = 60.0;

/// The room in which `part` can be seen without scrolling, if `show` has it.
pub fn room_for(show: &[NavPart], part: NavPart) -> Option<Vec2> {
    let before = show.iter().take_while(|other| **other != part);
    let is_there = show.contains(&part);
    let height = |part: &NavPart| if *part == NavPart::Library { GAP + LEAST_LISTED as f32 * ROW } else { ROW };
    is_there.then(|| vec2(LEAST_WIDTH, before.map(height).sum::<f32>() + height(&part)))
}

impl App {
    pub(super) fn piece_text_nav(&mut self, ui: &mut Ui, show: &[NavPart]) {
        let words = show.iter().filter(|part| **part != NavPart::Library).count();
        let for_playlists = (ui.available_height() - GAP - words as f32 * ROW).max(LEAST_LISTED as f32 * ROW);
        egui::ScrollArea::vertical().id_salt("nav_scroll").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let on_page = !self.wall.is_open;
            for part in show {
                match part {
                    NavPart::Home => {
                        let is_shown = on_page && self.view == View::Playlists && self.open_playlist.is_none();
                        if entry(ui, "Home", is_shown).clicked() {
                            self.go_home();
                        }
                    }
                    NavPart::Search => {
                        if entry(ui, "Search", on_page && self.view == View::Search).clicked() {
                            self.go_search();
                            self.focus_search(ui.ctx());
                        }
                    }
                    NavPart::Playlists => {
                        if entry(ui, "Playlists", self.shows_wall(WallKind::Playlists)).clicked() {
                            self.wants.push(Want::Wall(WallKind::Playlists));
                        }
                    }
                    NavPart::Mixes => {
                        if entry(ui, "Mixes", self.shows_wall(WallKind::Mixes)).clicked() {
                            self.wants.push(Want::Wall(WallKind::Mixes));
                        }
                    }
                    NavPart::Artists => {
                        if entry(ui, "Artists", self.shows_wall(WallKind::Artists)).clicked() {
                            self.wants.push(Want::Wall(WallKind::Artists));
                        }
                    }
                    NavPart::Settings => {
                        let has_news = self.has_news();
                        let (button, word) = entry_beside(ui, "Settings", false, if has_news { DOT.x } else { 0.0 });
                        let is_first = self.rects.settings.is_none();
                        self.settings_menu_button(&button);
                        self.rects.settings_is_a_word |= is_first && self.rects.settings.is_some();
                        if has_news {
                            let dot = pos2(button.rect.left() + word + DOT.x - DOT.y / 2.0, button.rect.center().y);
                            ui.painter().circle_filled(dot, DOT.y / 2.0, look().accent);
                        }
                    }
                    NavPart::Library => self.listed_playlists(ui, for_playlists),
                }
            }
        });
    }

    fn listed_playlists(&mut self, ui: &mut Ui, height: f32) {
        ui.add_space(GAP);
        let count = self.known_playlist_count();
        // Tab goes to what comes next in the frame, so the names around those in sight are there too. A wall in motion
        // takes the keyboard from what cannot be seen.
        let around = usize::from(self.wall.is_at_rest());
        let list = egui::ScrollArea::vertical().id_salt("nav_playlists").auto_shrink([false, true]).animated(false);
        list.min_scrolled_height(height).max_height(height).show_viewport(ui, |ui, seen| {
            ui.set_height(count as f32 * ROW);
            let first = ((seen.top() / ROW).floor().max(0.0) as usize).saturating_sub(around).min(count);
            let end = ((seen.bottom() / ROW).ceil().max(0.0) as usize + around).clamp(first, count);
            let top = ui.max_rect().top();
            let rows = Rect::from_x_y_ranges(ui.max_rect().x_range(), top + first as f32 * ROW..=top + end as f32 * ROW);
            ui.allocate_new_ui(UiBuilder::new().max_rect(rows), |ui| {
                // a name keeps its id, and with it the keyboard and its menu, while the list scrolls
                ui.skip_ahead_auto_ids(first);
                self.playlist_names(ui, first..end);
            });
        });
    }

    fn playlist_names(&mut self, ui: &mut Ui, rows: Range<usize>) {
        let mut chosen = None;
        for playlist in self.known_playlists(rows) {
            let on_page = self.view == View::Playlists && !self.wall.is_open;
            let is_shown = on_page && self.open_playlist.as_ref().is_some_and(|open| open.uuid == playlist.uuid);
            let state = self.card_state(&playlist);
            let place = allocate_for(ui, vec2(ui.available_width(), ROW), state.id);
            let name = entry_at(ui, place, &playlist.title, is_shown, 0.0).0;
            if name.gained_focus() {
                ui.scroll_to_rect(name.rect, None);
            }
            let mut action = name.clicked().then_some(PlAction::Open);
            name.context_menu(|ui| with_look(popup_look(), || playlist_menu(ui, &state, &mut action)));
            chosen = action.map(|action| (playlist, action)).or(chosen);
        }
        if let Some((playlist, action)) = chosen {
            self.apply_pl_action(playlist, action);
        }
    }
}

/// A word, or the name of a playlist. The whole row can be clicked.
fn entry(ui: &mut Ui, label: &str, is_shown: bool) -> Response {
    entry_beside(ui, label, is_shown, 0.0).0
}

/// The same with some room left free behind it. Answers how wide the text is too.
fn entry_beside(ui: &mut Ui, label: &str, is_shown: bool, free: f32) -> (Response, f32) {
    let place = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    entry_at(ui, place, label, is_shown, free)
}

fn entry_at(ui: &Ui, (row, response): (Rect, Response), label: &str, is_shown: bool, free: f32) -> (Response, f32) {
    let l = look();
    pointer_on_hover(&response);
    let font = if is_shown { FontId::new(TEXT, ui::strong_family()) } else { FontId::proportional(TEXT) };
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), font, l.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width((row.width() - free).max(0.0));
    let text = ui.painter().layout_job(job);
    let (size, is_cut_off) = (text.size(), text.elided);
    let corner = pos2(row.left(), row.center().y - size.y / 2.0);
    ui.painter().galley(corner, text, l.text);
    if response.hovered() {
        ui.painter().hline(row.left()..=row.left() + size.x, corner.y + size.y, Stroke::new(1.0_f32, l.text));
    }
    (if is_cut_off { response.on_hover_text(label) } else { response }, size.x)
}

#[cfg(test)]
pub(super) mod tests {
    use eframe::egui::{vec2, Event, Key, Modifiers, PointerButton, Pos2, Rect};

    use super::super::tests::{flood, place, themed, WINDOW};
    use crate::app::test_app::{Drawn, TestApp};
    use crate::app::View as Page;
    use crate::model::Playlist;
    use crate::theme::parts::NavPart;
    use crate::update::Release;

    fn with_playlists(window: eframe::egui::Vec2, count: usize) -> TestApp {
        let mut test = flood(window);
        test.app.playlists = (1..=count).map(|n| Playlist { uuid: format!("p{n}"), title: format!("List {n}"), ..Default::default() }).collect();
        test.frame(vec![]);
        test
    }

    fn settled(test: &mut TestApp) -> Drawn {
        for _ in 0..5 {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    /// The text that is exactly `label` in the `nav`.
    #[track_caller]
    pub fn entry(test: &mut TestApp, label: &str) -> Rect {
        let drawn = settled(test);
        // Texts lie on whole pixels.
        let nav = place(test, "nav").expand(1.0);
        let all = drawn.texts(label);
        let found: Vec<Rect> = all.iter().copied().filter(|text| nav.contains_rect(*text)).collect();
        assert_eq!(found.len(), 1, "\"{label}\" in {nav:?}: {all:?}");
        found[0]
    }

    #[track_caller]
    pub fn choose(test: &mut TestApp, label: &str) -> Drawn {
        let at = entry(test, label).center();
        test.click(at);
        settled(test)
    }

    #[test]
    fn mixes_stands_below_playlists() {
        let mut test = with_playlists(WINDOW, 12);
        let [home, playlists, mixes, artists, settings] = ["Home", "Playlists", "Mixes", "Artists", "Settings"].map(|label| entry(&mut test, label).top());
        assert_eq!([playlists, mixes, artists, settings].map(|top| top - home), [72.0, 108.0, 144.0, 180.0]);
        assert_eq!(super::room_for(&[NavPart::Home, NavPart::Mixes, NavPart::Settings], NavPart::Settings).unwrap().y, 108.0);
    }

    #[test]
    fn the_text_nav_leads_everywhere() {
        let mut test = with_playlists(WINDOW, 12);
        choose(&mut test, "Search");
        test.frame(vec![Event::Text("neon".into())]);
        assert!(test.app.view == Page::Search && test.app.search_query == "neon", "{:?}", test.app.search_query);

        choose(&mut test, "Home");
        assert!(test.app.view == Page::Playlists && test.app.open_playlist.is_none());

        choose(&mut test, "List 4");
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.title.as_str()), Some("List 4"));

        choose(&mut test, "Playlists");
        assert!(test.app.wall.is_open && test.app.drawer.is_none());

        let settings = entry(&mut test, "Settings").center();
        test.click(settings);
        assert!(test.app.profile_menu_open && settled(&mut test).contains("Sign out"));
        test.click(settings);
        assert!(!test.app.profile_menu_open, "a second click closes the menu");
    }

    /// The names in the `nav` that can be seen, from the top.
    fn listed(test: &mut TestApp) -> Vec<(Rect, String)> {
        let drawn = settled(test);
        let nav = place(test, "nav").expand(1.0);
        let names = std::iter::once("Liked Songs".to_owned()).chain(test.app.playlists.iter().map(|playlist| playlist.title.clone()));
        let mut seen: Vec<(Rect, String)> = names.filter_map(|name| Some((*drawn.texts(&name).iter().find(|text| nav.contains_rect(**text))?, name))).collect();
        seen.sort_by(|a, b| a.0.top().total_cmp(&b.0.top()));
        seen
    }

    fn scroll(test: &mut TestApp, at: Pos2, by: f32) {
        test.frame(vec![Event::PointerMoved(at)]);
        test.frame(vec![Event::MouseWheel { unit: eframe::egui::MouseWheelUnit::Point, delta: vec2(0.0, by), modifiers: Default::default() }]);
        for _ in 0..40 {
            test.frame(vec![]);
        }
    }

    #[test]
    fn the_playlists_fill_the_room_there_is() {
        for window in [WINDOW, vec2(1920.0, 1200.0), vec2(2560.0, 1400.0)] {
            let mut test = with_playlists(window, 60);
            let seen = listed(&mut test);
            let names: Vec<&str> = seen.iter().map(|(_, name)| name.as_str()).collect();
            let wanted: Vec<String> = std::iter::once("Liked Songs".to_owned()).chain((1..seen.len()).map(|n| format!("List {n}"))).collect();
            assert_eq!(names, wanted, "{window:?}");
            let free = place(&test, "nav").bottom() - seen.last().unwrap().0.bottom();
            assert!(free < 1.5 * super::ROW, "{free} points stay empty in {window:?} below {} names", seen.len());
        }
        for count in [0, 1, 4] {
            assert_eq!(listed(&mut with_playlists(WINDOW, count)).len(), count + 1);
        }
    }

    #[test]
    fn a_part_of_the_library_is_what_all_of_it_has_there() {
        let app = with_playlists(WINDOW, 4).app;
        let uuids = |rows| app.known_playlists(rows).into_iter().map(|playlist| playlist.uuid).collect::<Vec<_>>();
        let all = uuids(0..usize::MAX);
        assert_eq!(all.len(), app.known_playlist_count());
        for start in 0..=all.len() {
            for end in start..=all.len() {
                assert_eq!(uuids(start..end), all[start..end], "{start}..{end}");
            }
        }
    }

    #[test]
    fn artists_are_not_counted_among_the_playlists() {
        let mut app = with_playlists(WINDOW, 4).app;
        let artist = crate::model::Artist { id: 7, name: "Marlow".into(), picture: None };
        app.saved.push(crate::model::Saved { added: None, list: artist.as_list() });
        assert_eq!((app.known_playlist_count(), app.known_playlists(0..usize::MAX).len()), (5, 5));
    }

    #[test]
    fn the_names_below_still_have_room() {
        let mut test = with_playlists(vec2(960.0, 600.0), 30);
        entry(&mut test, "Artists");
        // Where there is no room for them, all of the `nav` scrolls.
        let over_the_words = entry(&mut test, "Search").center();
        scroll(&mut test, over_the_words, -500.0);
        let seen = listed(&mut test).len();
        assert!(seen >= super::LEAST_LISTED, "{seen}");
    }

    #[test]
    fn only_the_playlists_scroll_and_the_words_stay() {
        let mut test = with_playlists(WINDOW, 60);
        let words = ["Home", "Search", "Playlists", "Settings"];
        let before = words.map(|word| entry(&mut test, word));
        let at = entry(&mut test, "List 2").center();
        scroll(&mut test, at, -9000.0);
        assert_eq!(words.map(|word| entry(&mut test, word)), before);
        assert_eq!(listed(&mut test).last().unwrap().1, "List 60");
        choose(&mut test, "List 58");
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.title.as_str()), Some("List 58"));
    }

    #[test]
    fn the_keyboard_gets_to_every_playlist_and_takes_the_list_along() {
        let mut test = with_playlists(WINDOW, 40);
        let nav = place(&test, "nav").expand(1.0);
        let mut press = |modifiers: Modifiers| {
            let tab = Event::Key { key: Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers };
            test.frame(vec![tab]);
            let drawn = settled(&mut test);
            let row = test.ctx.memory(|memory| memory.focused()).and_then(|id| test.ctx.read_response(id))?.rect;
            (1..=40).find(|n| drawn.texts(&format!("List {n}")).iter().any(|name| nav.contains_rect(*name) && row.contains(name.center()) && row.height() == super::ROW))
        };
        let down: Vec<usize> = (0..60).filter_map(|_| press(Modifiers::NONE)).take(40).collect();
        assert_eq!(down, (1..=40).collect::<Vec<_>>());
        let up: Vec<usize> = (0..60).filter_map(|_| press(Modifiers::SHIFT)).take(39).collect();
        assert_eq!(up, (1..40).rev().collect::<Vec<_>>());
    }

    #[test]
    fn what_comes_after_the_playlists_keeps_its_place() {
        let mut test = themed(
            "columns = [\"200\", \"1fr\"]\nrows = [\"1fr\", \"88\"]\nlayout = \"\"\"\nnav content\ncontrols controls\n\"\"\"\n[main.nav]\nstyle = \"text\"\nshow = [\"home\", \"library\", \"playlists\", \"settings\"]",
        );
        test.app.playlists = (1..=60).map(|n| Playlist { uuid: format!("p{n}"), title: format!("List {n}"), ..Default::default() }).collect();
        let last = listed(&mut test).last().unwrap().0;
        let (playlists, settings) = (entry(&mut test, "Playlists"), entry(&mut test, "Settings"));
        assert!(last.bottom() <= playlists.top() && playlists.bottom() <= settings.top(), "{last:?} {playlists:?} {settings:?}");
        test.app.playlists.truncate(2);
        assert!(entry(&mut test, "Playlists").top() - entry(&mut test, "List 2").bottom() < super::ROW, "no hole behind a short list");
    }

    #[test]
    fn of_a_thousand_playlists_only_those_in_sight_are_drawn() {
        let mut test = with_playlists(WINDOW, 1000);
        let at = entry(&mut test, "List 2").center();
        scroll(&mut test, at, -9000.0);
        let drawn = settled(&mut test);
        let count = (1..=1000).filter(|n| !drawn.texts(&format!("List {n}")).is_empty()).count();
        assert!((5..40).contains(&count), "{count}");
    }

    #[test]
    fn long_and_foreign_names_stay_in_their_places() {
        for name in ["All the songs that I wanted to hear again before the end of the year", "夜に駆ける 夜に駆ける 夜に駆ける 夜に駆ける", "أغاني الصيف", "🎧 🌊"] {
            for window in [WINDOW, vec2(1800.0, 640.0), vec2(960.0, 600.0), vec2(700.0, 500.0)] {
                let mut test = with_playlists(window, 3);
                test.app.playlists[0].title = name.into();
                test.app.current.as_mut().unwrap().title = name.into();
                // in a low window all of the `nav` scrolls, and the name may be below the edge
                let over_the_words = entry(&mut test, "Search").center();
                scroll(&mut test, over_the_words, -100.0);
                let in_nav = entry(&mut test, name);
                assert!(in_nav.height() < 36.0, "{name} in {window:?}: {in_nav:?}");
                let all = settled(&mut test).texts(name);
                let cell = place(&test, "title").expand(1.0);
                assert!(all.iter().any(|title| cell.contains_rect(*title)), "{name} in {window:?}: {all:?} in {cell:?}");
            }
        }
    }

    #[test]
    fn the_filter_in_the_library_does_not_empty_the_nav() {
        let mut test = with_playlists(WINDOW, 3);
        test.app.library_downloads = true;
        entry(&mut test, "List 3");
    }

    #[test]
    fn a_playlist_in_the_nav_has_its_menu() {
        let mut test = with_playlists(WINDOW, 12);
        let at = entry(&mut test, "List 2").center();
        let drawn = test.press(at, PointerButton::Secondary);
        assert!(["Play", "Open", "Edit details", "Delete"].iter().all(|label| drawn.contains(label)));
    }

    #[test]
    fn long_names_end_before_the_page() {
        let mut test = with_playlists(WINDOW, 2);
        let long = "A playlist whose name goes on for longer than anybody would want to read".to_owned();
        test.app.playlists[0].title.clone_from(&long);
        let name = entry(&mut test, &long);
        assert!(name.width() > 120.0 && name.right() <= place(&test, "nav").right(), "{name:?}");
    }

    #[test]
    fn news_put_a_dot_beside_settings() {
        let dots = |test: &mut TestApp| {
            let word = entry(test, "Settings");
            let drawn = settled(test);
            let is_dot = |shape: &&eframe::egui::epaint::ClippedShape| {
                let area = shape.shape.visual_bounding_rect();
                area.width() < 12.0 && (area.center().y - word.center().y).abs() < 3.0 && (4.0..20.0).contains(&(area.center().x - word.right()))
            };
            drawn.shapes.iter().filter(is_dot).count()
        };
        let mut test = flood(WINDOW);
        test.app.today = || (2026, 6);
        assert_eq!(dots(&mut test), 0);
        test.app.update.available = Some(Release { version: "9.9.9".into(), notes: String::new(), page: String::new(), asset: None });
        assert_eq!(dots(&mut test), 1);
        test.app.update.available = None;
        test.app.today = || (2026, 12);
        assert_eq!(dots(&mut test), 1, "the Rewind is there");
    }

    #[test]
    fn the_dot_of_news_can_be_seen_in_a_narrow_nav() {
        let mut test = themed(
            "columns = [\"62\", \"1fr\"]\nrows = [\"1fr\", \"88\"]\nlayout = \"\"\"\nnav content\ncontrols controls\n\"\"\"\n[main.nav]\nstyle = \"text\"",
        );
        test.app.today = || (2026, 12);
        let word = entry(&mut test, "Settings");
        let drawn = settled(&mut test);
        let nav = place(&test, "nav");
        let dots: Vec<Rect> = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
            eframe::egui::Shape::Circle(dot) if dot.radius == 4.0 => Some(dot.visual_bounding_rect()),
            _ => None,
        }).collect();
        assert!(dots.len() == 1 && nav.contains_rect(dots[0]) && dots[0].left() > word.right(), "{dots:?} beside {word:?} in {nav:?}");
    }

    #[test]
    fn a_low_window_scrolls_to_the_last_playlist() {
        let mut test = with_playlists(vec2(700.0, 300.0), 12);
        let at = place(&test, "nav").center();
        scroll(&mut test, at, -500.0);
        scroll(&mut test, at, -500.0);
        choose(&mut test, "List 12");
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.title.as_str()), Some("List 12"));
    }

    #[test]
    fn the_page_that_is_shown_is_heavier() {
        let weight = |test: &mut TestApp, label: &str| {
            let nav = place(test, "nav");
            let drawn = settled(test);
            let family = drawn.shapes.iter().find_map(|clipped| match &clipped.shape {
                eframe::egui::Shape::Text(text) if text.galley.text() == label && nav.contains(text.pos) => Some(text.galley.job.sections[0].format.font_id.family.clone()),
                _ => None,
            });
            family.unwrap() == crate::ui::strong_family()
        };
        let mut test = with_playlists(WINDOW, 3);
        assert_eq!(["Home", "Search", "List 2"].map(|label| weight(&mut test, label)), [true, false, false]);
        choose(&mut test, "List 2");
        assert_eq!(["Home", "Search", "List 2"].map(|label| weight(&mut test, label)), [false, false, true]);
    }
}
