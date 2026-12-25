//! The way around in words: a `nav` with `style = "text"`.

use eframe::egui::{self, pos2, vec2, FontId, Response, Sense, Stroke, Ui, Vec2};

use super::Drawer;
use crate::app::{playlist_menu, App, PlAction, View};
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
            for part in show {
                match part {
                    NavPart::Home => {
                        let is_shown = self.view == View::Playlists && self.open_playlist.is_none();
                        if entry(ui, "Home", is_shown).clicked() {
                            self.go_home();
                        }
                    }
                    NavPart::Search => {
                        if entry(ui, "Search", self.view == View::Search).clicked() {
                            self.go_search();
                            self.focus_search(ui.ctx());
                        }
                    }
                    NavPart::Playlists => {
                        if entry(ui, "Playlists", false).clicked() {
                            self.open_drawer(Drawer::Library);
                        }
                    }
                    NavPart::Settings => {
                        let button = entry(ui, "Settings", false);
                        self.settings_menu_button(&button);
                        if self.has_news() {
                            let word = ui.painter().layout_no_wrap("Settings".into(), FontId::proportional(TEXT), look().text).size().x;
                            ui.painter().circle_filled(pos2(button.rect.left() + word + 12.0, button.rect.center().y), 4.0, look().accent);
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
        for playlist in self.known_playlists().into_iter().take(LISTED) {
            let is_shown = self.view == View::Playlists && self.open_playlist.as_ref().is_some_and(|open| open.uuid == playlist.uuid);
            let name = entry(ui, &playlist.title, is_shown);
            let mut action = name.clicked().then_some(PlAction::Open);
            let state = self.card_state(&playlist.uuid);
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
    let l = look();
    let (row, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    pointer_on_hover(&response);
    let font = if is_shown { FontId::new(TEXT, ui::strong_family()) } else { FontId::proportional(TEXT) };
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_owned(), font, l.text);
    job.wrap = egui::text::TextWrapping::truncate_at_width(row.width());
    let text = ui.painter().layout_job(job);
    let (size, is_cut_off) = (text.size(), text.elided);
    let corner = pos2(row.left(), row.center().y - size.y / 2.0);
    ui.painter().galley(corner, text, l.text);
    if response.hovered() {
        ui.painter().hline(row.left()..=row.left() + size.x, corner.y + size.y, Stroke::new(1.0_f32, l.text));
    }
    if is_cut_off { response.on_hover_text(label) } else { response }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{vec2, Event, PointerButton, Rect};

    use super::super::tests::{flood, place, WINDOW};
    use super::super::Drawer;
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
        assert_eq!(test.app.drawer, Some(Drawer::Library));
        test.app.drawer = None;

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
