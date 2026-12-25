//! The way around in words: a `nav` with `style = "text"`.

use eframe::egui::{self, pos2, vec2, FontId, Rect, Response, Sense, Stroke, Ui, Vec2};

use super::Want;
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
const LISTED: usize = 5;
/// The dot for news: how wide it is with the gap before it, and without.
const DOT: Vec2 = vec2(16.0, 8.0);
/// Any of the words can still be told from the others.
const LEAST_WIDTH: f32 = 60.0;

/// The room in which `part` can be seen without scrolling, if `show` has it.
pub fn room_for(show: &[NavPart], part: NavPart) -> Option<Vec2> {
    let before = show.iter().take_while(|other| **other != part);
    let is_there = show.contains(&part);
    let height = |part: &NavPart| if *part == NavPart::Library { GAP + LISTED as f32 * ROW } else { ROW };
    is_there.then(|| vec2(LEAST_WIDTH, before.map(height).sum::<f32>() + height(&part)))
}

impl App {
    pub(super) fn piece_text_nav(&mut self, ui: &mut Ui, show: &[NavPart]) {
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
                        if entry(ui, "Playlists", self.wall.is_open).clicked() {
                            self.wants.push(Want::Wall);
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
                    NavPart::Library => self.first_playlists(ui),
                }
            }
        });
    }

    fn first_playlists(&mut self, ui: &mut Ui) {
        ui.add_space(GAP);
        let mut chosen = None;
        for playlist in self.known_playlists(LISTED) {
            let on_page = self.view == View::Playlists && !self.wall.is_open;
            let is_shown = on_page && self.open_playlist.as_ref().is_some_and(|open| open.uuid == playlist.uuid);
            let state = self.card_state(&playlist.uuid);
            let place = allocate_for(ui, vec2(ui.available_width(), ROW), state.id);
            let name = entry_at(ui, place, &playlist.title, is_shown, 0.0).0;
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
mod tests {
    use eframe::egui::{vec2, Event, PointerButton, Rect};

    use super::super::tests::{flood, place, themed, WINDOW};
    use crate::app::test_app::{Drawn, TestApp};
    use crate::app::View as Page;
    use crate::model::Playlist;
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
    fn entry(test: &mut TestApp, label: &str) -> Rect {
        let drawn = settled(test);
        // Texts lie on whole pixels.
        let nav = place(test, "nav").expand(1.0);
        let all = drawn.texts(label);
        let found: Vec<Rect> = all.iter().copied().filter(|text| nav.contains_rect(*text)).collect();
        assert_eq!(found.len(), 1, "\"{label}\" in {nav:?}: {all:?}");
        found[0]
    }

    #[track_caller]
    fn choose(test: &mut TestApp, label: &str) -> Drawn {
        let at = entry(test, label).center();
        test.click(at);
        settled(test)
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

    #[test]
    fn only_five_playlists_are_listed() {
        let listed = |count: usize| {
            let mut test = with_playlists(WINDOW, count);
            let drawn = settled(&mut test);
            let nav = place(&test, "nav");
            let names = std::iter::once("Liked Songs".to_owned()).chain((1..=count).map(|n| format!("List {n}")));
            let mut seen: Vec<(f32, String)> = names.filter_map(|name| Some((drawn.texts(&name).iter().find(|text| nav.contains_rect(**text))?.top(), name))).collect();
            seen.sort_by(|a, b| a.0.total_cmp(&b.0));
            seen.into_iter().map(|(_, name)| name).collect::<Vec<_>>()
        };
        assert_eq!(listed(12), ["Liked Songs", "List 1", "List 2", "List 3", "List 4"]);
        assert_eq!(listed(1), ["Liked Songs", "List 1"]);
        assert_eq!(listed(0), ["Liked Songs"]);
    }

    #[test]
    fn long_and_foreign_names_stay_in_their_places() {
        for name in ["All the songs that I wanted to hear again before the end of the year", "夜に駆ける 夜に駆ける 夜に駆ける 夜に駆ける", "أغاني الصيف", "🎧 🌊"] {
            for window in [WINDOW, vec2(1800.0, 640.0), vec2(960.0, 600.0), vec2(700.0, 500.0)] {
                let mut test = with_playlists(window, 3);
                test.app.playlists[0].title = name.into();
                test.app.current.as_mut().unwrap().title = name.into();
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
        let nav = place(&test, "nav");
        let wheel = Event::MouseWheel { unit: eframe::egui::MouseWheelUnit::Point, delta: vec2(0.0, -500.0), modifiers: Default::default() };
        test.frame(vec![Event::PointerMoved(nav.center())]);
        test.frame(vec![wheel]);
        for _ in 0..30 {
            test.frame(vec![]);
        }
        choose(&mut test, "List 4");
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.title.as_str()), Some("List 4"));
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
