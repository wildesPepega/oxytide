//! The settings lead out of a theme that nobody can use, so they and the dialogs have to work in every window and
//! with every font.

use std::time::Duration;

use eframe::egui::{pos2, vec2, Event, Id, Modifiers, MouseWheelUnit, Pos2, Rect, Shape, Vec2};

use super::test_app::{Drawn, TestApp};
use super::{jam, Dialog, SettingsTab};
use crate::theme::files::{FLOOD, GLASS};
use crate::theme::fonts::are_of_a_theme;
use crate::theme::read::Design;
use crate::theme::test_fonts::largest;
use crate::ui::icons;

const WINDOWS: [Vec2; 4] = [vec2(480.0, 300.0), vec2(760.0, 440.0), vec2(960.0, 600.0), vec2(1440.0, 900.0)];

fn all(test: &TestApp) -> Rect {
    Rect::from_min_size(Pos2::ZERO, test.window)
}

/// In both fonts and all windows.
fn everywhere(check: impl Fn(&mut TestApp, &str)) {
    for window in WINDOWS {
        for has_large_font in [false, true] {
            let mut test = TestApp::new(window);
            if has_large_font {
                test = test.in_font(largest());
            }
            check(&mut test, &format!("{window:?}, large font: {has_large_font}"));
        }
    }
}

fn settled(test: &mut TestApp) -> Drawn {
    for _ in 0..5 {
        test.frame(vec![]);
    }
    test.frame(vec![])
}

/// Turns the wheel at `over` until all of the button with `text` can be seen in `area`, and gives its middle.
#[track_caller]
fn reach(test: &mut TestApp, over: Pos2, area: Rect, text: &str, place: &str) -> Pos2 {
    for turn in [400.0, -60.0] {
        for _ in 0..if turn > 0.0 { 20 } else { 200 } {
            let found = settled(test).texts(text).into_iter().find(|found| area.contains_rect(found.expand2(vec2(0.0, 8.0))));
            if let (Some(found), true) = (found, turn < 0.0) {
                return found.center();
            }
            let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, turn), modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved(over), wheel]);
        }
    }
    panic!("{place}: \"{text}\" cannot be reached");
}

/// What is left and right of the line between the pages and the page, without the scroll bars.
fn sides(test: &TestApp) -> [Rect; 2] {
    let window = test.ctx.memory(|memory| memory.area_rect(Id::new("settings_modal"))).unwrap().intersect(all(test));
    let line = window.left() + (window.width() * 0.4).min(216.0);
    // The bar for scrolling sideways lies on the last points inside the margin and takes the clicks there.
    let below = if test.window.x < 760.0 { 12.0 } else { 24.0 } + 14.0;
    [Rect::from_min_max(window.min, pos2(line, window.bottom())), Rect::from_min_max(pos2(line, window.top() + 14.0), window.max - vec2(0.0, below))]
}

#[test]
fn every_page_of_the_settings_and_the_picker_can_be_reached() {
    const PAGES: [(SettingsTab, &str); 11] = [
        (SettingsTab::Playback, icons::PLAY_CIRCLE),
        (SettingsTab::Equalizer, icons::SLIDERS),
        (SettingsTab::Downloads, icons::DOWNLOAD_SIMPLE),
        (SettingsTab::Discord, icons::DISCORD_LOGO),
        (SettingsTab::Scrobbling, icons::VINYL_RECORD),
        (SettingsTab::Overlay, icons::BROADCAST),
        (SettingsTab::Jam, icons::USERS_THREE),
        (SettingsTab::System, icons::DESKTOP),
        (SettingsTab::Shortcuts, icons::KEYBOARD),
        (SettingsTab::Account, icons::USER_CIRCLE),
        (SettingsTab::Appearance, icons::PALETTE),
    ];
    everywhere(|test, place| {
        let has_large_font = test.app.cfg.theme != GLASS;
        if !has_large_font {
            test.app.cfg.theme.clear();
            test.wait_for_fonts();
        }
        // the picked design that brings the large font
        let large = has_large_font.then(|| Design::clone(&test.app.design));
        test.app.settings_open = true;
        settled(test);
        let [pages, _] = sides(test);
        for (tab, icon) in PAGES {
            let icon = reach(test, pages.center(), pages, icon, place);
            test.click(icon);
            assert!(test.app.settings_tab == tab, "{place}: {icon:?}");
        }
        for (name, id) in [("Glass", GLASS), ("Flood", FLOOD)] {
            // The large font comes with a picked theme and goes with the next click in the list.
            if let Some(design) = &large {
                test.pick(design.clone());
                test.wait_for_fonts();
            }
            settled(test);
            let page = sides(test)[1];
            let pill = reach(test, page.center(), page, name, place);
            if has_large_font {
                assert!(are_of_a_theme(&test.ctx.fonts(|fonts| fonts.lock().fonts.definitions().clone())), "{place}: the large font is gone");
            }
            test.click(pill);
            assert_eq!(test.app.cfg.theme, id, "{place}");
        }
    });
}

#[test]
fn the_buttons_for_theme_files_can_be_clicked() {
    everywhere(|test, place| {
        test.app.settings_open = true;
        test.app.settings_tab = SettingsTab::Appearance;
        settled(test);
        let page = sides(test)[1];
        for label in ["Copy this theme", "Reload", "Open folder"] {
            let button = reach(test, page.center(), page, label, place);
            let asked = test.app.themes.go_silent();
            test.click(button);
            assert!(asked() > 0, "{place}: {label}");
            test.app.themes.come_back();
        }
    });
}

#[test]
fn the_settings_window_shrinks_only_where_it_was_larger_than_the_window() {
    let size = |window: Vec2| {
        let mut test = TestApp::new(window);
        test.app.settings_open = true;
        settled(&mut test);
        test.ctx.memory(|memory| memory.area_rect(Id::new("settings_modal"))).unwrap().size()
    };
    // As it was before it could shrink. The line around it takes 2 points.
    for (window, before) in [
        (vec2(762.0, 640.0), vec2(762.0, 640.0)),
        (vec2(900.0, 700.0), vec2(782.0, 640.0)),
        (vec2(960.0, 800.0), vec2(842.0, 662.0)),
        (vec2(1440.0, 900.0), vec2(1122.0, 762.0)),
        (vec2(1920.0, 1200.0), vec2(1122.0, 782.0)),
    ] {
        assert_eq!(size(window), before, "{window:?}");
    }
    for (window, now) in [
        (vec2(960.0, 600.0), vec2(842.0, 600.0)),
        (vec2(760.0, 440.0), vec2(760.0, 440.0)),
        (vec2(480.0, 300.0), vec2(480.0, 300.0)),
        (vec2(300.0, 200.0), vec2(300.0, 200.0)),
    ] {
        assert_eq!(size(window), now, "{window:?}");
    }
}

#[test]
fn a_settings_window_without_anything_beside_it_has_a_button_to_close_it() {
    for (window, has_button) in [(vec2(480.0, 300.0), true), (vec2(760.0, 440.0), true), (vec2(480.0, 900.0), false), (vec2(960.0, 600.0), false), (vec2(1440.0, 900.0), false)] {
        let mut test = TestApp::new(window);
        test.app.settings_open = true;
        let close = settled(&mut test).texts(icons::X);
        assert_eq!(!close.is_empty(), has_button, "{window:?}");
        if let Some(close) = close.first() {
            test.click(close.center());
            assert!(!test.app.settings_open, "{window:?}");
        }
    }
}

#[test]
fn the_buttons_of_every_dialog_can_be_clicked() {
    let edit = || Dialog::Edit {
        uuid: "Morning".into(),
        title: "Morning".into(),
        description: "One\nTwo\nThree\nFour\nFive".into(),
        cover: None,
        current: Some("https://nowhere.invalid/x.jpg".into()),
        remove: false,
    };
    let start = || jam::JamIntent::Start { server: String::new(), settings: Default::default() };
    type Open<'a> = &'a dyn Fn() -> Dialog;
    // The last one says whether a click on the first button does nothing but close the dialog here.
    let dialogs: [(&str, Open<'_>, bool); 9] = [
        ("Save", &edit, true),
        ("Create", &|| Dialog::Create { text: "New".into() }, true),
        ("Create", &|| Dialog::NewWith { text: "New ".repeat(40), songs: super::Songs::These(vec![super::Song { id: 1, is_video: false }]) }, true),
        ("Save", &|| Dialog::SaveQueue { text: "New".into() }, true),
        ("Delete", &|| Dialog::Delete { uuid: "Evening".into(), title: "Evening ".repeat(20) }, true),
        ("Join", &|| Dialog::JamJoin { code: String::new(), server: String::new(), error: Some("why ".repeat(40)) }, false),
        ("Start", &|| Dialog::JamStart { name: String::new(), server: String::new(), direct: false }, false),
        ("Continue", &|| Dialog::JamName { name: String::new(), then: start() }, false),
        ("Remove", &|| Dialog::JamKick { sender: Default::default(), name: "Someone".into() }, true),
    ];
    everywhere(|test, place| {
        for (first, open, can_go) in &dialogs {
            let place = format!("{place}, {first}");
            for label in [*first, "Cancel"] {
                test.app.dialog = Some(open());
                let drawn = settled(test);
                let [go, cancel] = [*first, "Cancel"].map(|label| *drawn.texts(label).last().unwrap_or_else(|| panic!("{place}: no \"{label}\"")));
                assert!(all(test).contains_rect(go) && all(test).contains_rect(cancel) && !go.intersects(cancel), "{place}: {go:?}, {cancel:?}");
                if label == "Cancel" || *can_go {
                    test.click(if label == "Cancel" { cancel } else { go }.center());
                    assert!(test.app.dialog.is_none(), "{place}: {label}");
                }
            }
        }
    });
}

#[test]
fn the_buttons_are_as_far_below_the_last_field_as_before_the_dialogs_could_scroll() {
    let edit = Dialog::Edit { uuid: "Morning".into(), title: "Morning".into(), description: String::new(), cover: None, current: None, remove: false };
    let create = Dialog::Create { text: "New".into() };
    for (dialog, first, before) in [(edit, "Save", 7.0), (create, "Create", 17.0)] {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.dialog = Some(dialog);
        let drawn = settled(&mut test);
        let label = drawn.texts(first).last().unwrap().center();
        let rects = || drawn.shapes.iter().filter_map(|clipped| if let Shape::Rect(shape) = &clipped.shape { Some(shape.rect) } else { None });
        let button = rects().filter(|rect| rect.contains(label)).min_by(|a, b| a.area().total_cmp(&b.area())).unwrap();
        let field = rects().filter(|rect| rect.left() == button.left() && rect.bottom() <= button.top()).map(|rect| rect.bottom()).fold(0.0, f32::max);
        assert_eq!(button.top() - field, before, "{first}");
    }
}

#[test]
fn a_long_description_keeps_its_space_above_the_buttons() {
    for (lines, before) in [(5, 26.0), (6, 19.0), (12, 19.0)] {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        let description = vec!["Line"; lines].join("\n");
        test.app.dialog = Some(Dialog::Edit { uuid: "Morning".into(), title: "Morning".into(), description: description.clone(), cover: None, current: None, remove: false });
        let drawn = settled(&mut test);
        let label = drawn.texts("Save").last().unwrap().center();
        let rects = drawn.shapes.iter().filter_map(|clipped| if let Shape::Rect(shape) = &clipped.shape { Some(shape.rect) } else { None });
        let button = rects.filter(|rect| rect.contains(label)).min_by(|a, b| a.area().total_cmp(&b.area())).unwrap();
        assert_eq!((button.top() - drawn.texts(&description)[0].bottom()).round(), before, "{lines} lines");
    }
}

#[test]
fn a_toast_lies_over_the_settings_and_inside_the_window() {
    everywhere(|test, place| {
        let toast = |test: &mut TestApp| {
            test.app.toast("own.toml: line 3: ".to_owned() + &"wide words ".repeat(20));
            settled(test);
            assert!(test.app.toast.is_some(), "{place}");
        };
        toast(test);
        test.app.settings_open = true;
        settled(test);
        test.click(sides(test)[1].center());
        toast(test);
        let shapes = test.frame(vec![]).shapes;
        let message = shapes.iter().rposition(|clipped| matches!(clipped.shape, Shape::Text(_))).unwrap();
        let Shape::Text(text) = &shapes[message].shape else { unreachable!() };
        assert!(text.galley.text().contains("wide words"), "{place}: the settings have no text above it");
        let text = text.visual_bounding_rect();
        let boxes = shapes[..message].iter().filter_map(|clipped| if let Shape::Rect(shape) = &clipped.shape { Some(shape.rect) } else { None });
        let shown = boxes.rev().find(|rect| rect.contains_rect(text)).unwrap();
        assert!(all(test).contains_rect(shown), "{place}: {shown:?}");
        test.app.settings_open = false;
        test.app.queue_remove(2);
        test.app.toast.as_mut().unwrap().1 -= Duration::from_secs(1);
        let button = settled(test).texts("Undo")[0];
        assert!(all(test).contains_rect(button), "{place}: {button:?}");
    });
}
