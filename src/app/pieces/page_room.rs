//! Finds out whether the page and the play button have room, and gives them some.

#[cfg(test)]
use eframe::egui::Rect;
use eframe::egui::{Ui, Vec2};

use super::more::with_room;
use super::place_of;
use crate::app::App;
use crate::theme::layout::{inside, Cell, Drawing, Placed, What};
use crate::theme::parts::Piece;
use crate::theme::read::has;
use crate::theme::room::{make_room, needed, Test};

impl App {
    /// `drawing` with smaller sizes, if the page or the play button has too little room where `placed` puts
    /// it. A view that is not shown is only estimated.
    pub(super) fn with_room_for_page(&mut self, ui: &Ui, drawing: &Drawing, placed: &[Placed], is_shown: bool) -> Option<Drawing> {
        let (area, window) = (ui.max_rect(), ui.ctx().screen_rect().size());
        let needed = needed(window);
        let has_room = || needed.iter().all(|(test, least)| with_room(placed, window, *least, test).is_some());
        if !self.design.makes_room || !has(drawing, &needed[0].0) || has_room() {
            return None;
        }
        let names: Vec<(&str, Vec2)> =
            needed.iter().filter_map(|(test, least)| Some((name_of(drawing, placed, window, *test, *least)?, *least))).collect();
        Some(if is_shown {
            make_room(drawing, &names, area, window, &mut |cell, room| self.measure_shown(ui, cell, room))
        } else {
            self.estimating(|app| make_room(drawing, &names, area, window, &mut |cell, room| app.estimate(ui, cell, room)))
        })
    }
}

#[cfg(test)]
pub fn found(placed: &[Placed], window: Vec2) -> [Option<Rect>; 2] {
    needed(window).map(|(test, _)| {
        let rects = placed.iter().filter_map(|Placed { cell, rect }| match &cell.what {
            What::Piece(piece) if test(piece) => Some(inside(*rect, &piece.style.padding, window)),
            _ => None,
        });
        rects.max_by(|a, b| a.area().total_cmp(&b.area()))
    })
}

#[cfg(test)]
pub fn places(placed: &[Placed]) -> Vec<(String, Rect)> {
    placed.iter().map(|placed| (placed.cell.name.clone(), placed.rect)).collect()
}

/// Of several elements that pass the `test`, the one that comes closest to having enough room. It is the last
/// one that had enough, so nothing jumps once it has not.
fn name_of<'d>(drawing: &'d Drawing, placed: &[Placed], window: Vec2, test: Test, least: Vec2) -> Option<&'d str> {
    let mut found = Vec::new();
    collect(drawing, test, &mut found);
    let share = |(cell, piece): &(&Cell, &Piece)| {
        let room = place_of(placed, cell).map_or(Vec2::ZERO, |rect| inside(rect, &piece.style.padding, window).size());
        (room / least).min_elem()
    };
    found.into_iter().max_by(|a, b| share(a).total_cmp(&share(b))).map(|(cell, _)| cell.name.as_str())
}

fn collect<'d>(drawing: &'d Drawing, test: Test, found: &mut Vec<(&'d Cell, &'d Piece)>) {
    for cell in &drawing.cells {
        match &cell.what {
            What::Group(inner, _) => collect(inner, test, found),
            What::Piece(piece) if test(piece) => found.push((cell, piece)),
            What::Piece(_) => {}
        }
    }
}

#[cfg(test)]
pub mod tests {
    use eframe::egui::{vec2, Color32, Rect, Vec2};

    use super::App;
    use crate::app::test_app::TestApp;
    use crate::theme::old::CustomTheme;
    use crate::theme::read::{read, Design};

    const BOARD: &str = include_str!("../../../examples/themes/board.toml");
    const GLASS: &str = include_str!("../../theme/glass.toml");
    /// Half of the least button, and less than any whole one that moves into the "…" menu.
    const BUTTON: f32 = 15.0;

    /// Of one element, from one window to the next.
    pub struct Change {
        pub window: Vec2,
        pub name: String,
        pub size: Vec2,
        /// The most that something changes in the drawing without more room for the page.
        pub unscaled: Vec2,
        /// The width of the buttons that came or went.
        pub buttons: f32,
    }

    pub fn changes(test: &mut TestApp, windows: impl Iterator<Item = Vec2>) -> Vec<Change> {
        type Places = Vec<(String, Rect)>;
        let compare = |old: &Places, new: &Places| -> Vec<(String, Vec2)> {
            let old_size = |name: &str| old.iter().find(|(other, _)| other == name).map(|(_, rect)| rect.size());
            new.iter().filter_map(|(name, rect)| Some((name.clone(), rect.size() - old_size(name)?))).collect()
        };
        let mut before: Option<[Places; 2]> = None;
        let mut changes = Vec::new();
        for window in windows {
            test.window = window;
            // What is as large as its room follows one frame later.
            for _ in 0..if before.is_none() { 6 } else { 2 } {
                test.frame(vec![]);
            }
            let App { rects, .. } = &mut test.app;
            let now = [std::mem::take(&mut rects.places), std::mem::take(&mut rects.unscaled)];
            if let Some(before) = &before {
                let [own, unscaled] = [0, 1].map(|index| compare(&before[index], &now[index]));
                let unscaled = unscaled.iter().fold(Vec2::ZERO, |most, (_, size)| most.max(size.abs()));
                let controls = own.iter().filter(|(name, _)| name.starts_with("controls")).map(|(_, size)| size.x.abs());
                let buttons = controls.filter(|change| *change > BUTTON).fold(0.0, f32::max);
                changes.extend(own.into_iter().map(|(name, size)| Change { window, name, size, unscaled, buttons }));
            }
            before = Some(now);
        }
        changes
    }

    #[test]
    fn nothing_jumps_while_the_window_gets_smaller() {
        for (design, text, breakpoint) in [("Glass", GLASS, None), ("Board", BOARD, Some(899.0))] {
            for state in 0..4 {
                let sweeps: [Vec<Vec2>; 3] = [
                    (300..=1100).rev().map(|x| vec2(x as f32, 600.0)).collect(),
                    (300..=1100).rev().map(|x| vec2(x as f32, 330.0)).collect(),
                    (200..=700).rev().map(|y| vec2(960.0, y as f32)).collect(),
                ];
                for windows in sweeps {
                    let mut test = TestApp::new(windows[0]);
                    test.pick(read(text).unwrap());
                    [test.app.queue_open, test.app.cfg.sidebar_expanded] = [1, 2].map(|bit| state & bit != 0);
                    for Change { window, name, size, buttons, .. } in changes(&mut test, windows.into_iter()) {
                        let case = format!("{design} {state}, {window:?}: {name} by {size:?}");
                        assert!(size.y.abs() < 3.0 && size.y < 0.1, "{case}");
                        if breakpoint != Some(window.x) {
                            assert!(size.x.abs() < 3.0 + buttons && size.x < 0.1 + buttons, "{case}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn glass_and_colour_themes_are_never_scaled() {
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
        let scaled = |design: Option<Design>| {
            let mut scaled = 0;
            for zoom in [1.0, 1.25, 1.5] {
                for state in 0..4 {
                    let mut test = TestApp::new(vec2(960.0, 600.0) / zoom);
                    test.ctx.set_zoom_factor(zoom);
                    if let Some(design) = &design {
                        test.pick(design.clone());
                    }
                    [test.app.queue_open, test.app.cfg.sidebar_expanded] = [1, 2].map(|bit| state & bit != 0);
                    test.frame(vec![]);
                    for (x, y) in (480..=960).step_by(24).flat_map(|x| (300..=600).step_by(30).map(move |y| (x, y))) {
                        test.window = vec2(x as f32, y as f32) / zoom;
                        test.frame(vec![]);
                        let window = test.ctx.screen_rect().size();
                        assert!((window - test.window).abs().max_elem() < 0.1, "{window:?} for {x} x {y} at {zoom}");
                        scaled += usize::from(test.app.rects.places != test.app.rects.unscaled);
                    }
                }
            }
            scaled
        };
        assert_eq!(scaled(None), 0);
        assert_eq!(scaled(Some(Design::with_old_colors(blue))), 0);
        assert!(scaled(Some(read(GLASS).unwrap())) > 100, "the same drawing in a file of format 2 is");
    }

    #[test]
    fn columns_under_a_page_that_spans_them_do_not_flicker() {
        let text = "format = 2\nname = \"Span\"\n[main]\ncolumns = [\"60%\", \"1fr\", \"2fr\", \"40%\"]\nrows = [\"1fr\", 60]\n\
                    column_gap = \"2vw\"\nlayout = \"title body body artist\\ncontrols controls controls controls\"\n\
                    [main.body]\ncolumns = [\"1fr\", \"2fr\"]\nrows = [30, \"1fr\"]\ncolumn_gap = 20\n\
                    layout = \"seek settings\\ncontent content\"";
        let mut test = TestApp::new(vec2(960.0, 600.0));
        test.pick(read(text).unwrap());
        for Change { window, name, size, .. } in changes(&mut test, (500..=960).rev().map(|x| vec2(x as f32, 600.0))) {
            assert!(size.x.abs() < 3.0, "{window:?}: {name} by {size:?}");
        }
    }

    #[test]
    fn of_two_play_buttons_the_one_that_had_room_keeps_it() {
        let text = "format = 2\nname = \"Two\"\n[main]\ncolumns = [100, \"1fr\"]\nrows = [\"1fr\", 20, \"10vh\"]\n\
                    layout = \"content content\\ncontrols controls\\ncontrols-2 settings\"\n\
                    [main.controls]\nbuttons = [\"play\"]\n[main.controls-2]\nbuttons = [\"play\"]";
        let mut test = TestApp::new(vec2(960.0, 330.0));
        test.pick(read(text).unwrap());
        let heights = (270..=330).rev().map(|y| vec2(960.0, y as f32));
        for Change { window, name, size, .. } in changes(&mut test, heights) {
            assert!(size.y.abs() < 2.0, "{window:?}: {name} by {size:?}");
        }
        test.frame(vec![]);
        assert!(test.app.rects.places != test.app.rects.unscaled, "it was made higher in the end");
    }

    #[test]
    fn the_page_does_not_jitter_between_high_rows() {
        let text = "format = 2\nname = \"Rows\"\n[main]\nrows = [\"1fr\", 450, 300]\nrow_gap = 12\npadding = 20\n\
                    layout = \"content\\ncontrols\\nsettings\"";
        let mut test = TestApp::new(vec2(960.0, 1200.0));
        test.pick(read(text).unwrap());
        let heights = (300..=1200).rev().map(|y| vec2(960.0, y as f32));
        for Change { window, name, size, .. } in changes(&mut test, heights) {
            assert!((-1.1..=0.01).contains(&size.y), "{window:?}: {name} by {size:?}");
        }
    }
}
