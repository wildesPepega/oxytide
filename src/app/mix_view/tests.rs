use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{pos2, vec2, CursorIcon, Event, Key, Modifiers, PointerButton, Pos2, Rect, Shape as Painted, Vec2};

use super::*;
use crate::app::pieces::accepted_designs;
use crate::app::test_app::{song, Drawn, TestApp};
use crate::audio::Audio;
use crate::beat::{Grid, Shape};
use crate::theme::files::{FLOOD, GLASS};
use crate::theme::read::read;
use crate::transition::edit::Lane;
use crate::transition::Kind;

const OLD: &str = "The one that ends";
const NEW: &str = "The one that begins";
const NOTE: &str = "Kept on this computer. TIDAL has no place for transitions, so others do not hear them.";
const WAITING: &str = "Finding the beat of both songs…";
const WINDOWS: [Vec2; 3] = [vec2(1440.0, 900.0), vec2(700.0, 500.0), vec2(480.0, 300.0)];

/// 200 s long with an intro of 8 bars.
fn shape(bpm: f64) -> Shape {
    let bar = 240.0 / bpm;
    let loud_to = (190.0 / bar).floor() * bar;
    Shape { seconds: 200.0, sound_from: 0.0, loud_from: 8.0 * bar, loud_to, grid: Some(Grid { beat: bar / 4.0, first: 0.0, head: 3.0, tail: 3.0 }) }
}

fn without_shapes(window: Vec2) -> TestApp {
    let mut test = TestApp::new(window);
    test.app.playing = false;
    test.open_songs(40);
    let key = |mut track: Track, title: &str, key: &str| {
        (track.title, track.key, track.key_scale) = (title.into(), Some(key.into()), Some("MAJOR".into()));
        track
    };
    test.app.open_mix_editor("Morning", &key(song(31), OLD, "Bb"), &key(song(32), NEW, "F"));
    // tests have no file for transitions, which it says
    test.app.toast = None;
    test
}

fn give_shapes(test: &mut TestApp, bpm: [f64; 2]) {
    for (id, bpm) in [31, 32].into_iter().zip(bpm) {
        test.app.mixing.shape_arrived(id, Some(shape(bpm)));
    }
}

fn settle(test: &mut TestApp) -> Drawn {
    for _ in 0..15 {
        test.frame(vec![]);
    }
    test.frame(vec![])
}

fn opened(window: Vec2, bpm: [f64; 2]) -> TestApp {
    let mut test = without_shapes(window);
    give_shapes(&mut test, bpm);
    settle(&mut test);
    test
}

fn editor(test: &TestApp) -> &MixEditor {
    test.app.mix_editor.as_ref().expect("the editor is open")
}

fn draft(test: &TestApp) -> Draft {
    editor(test).draft().expect("a draft")
}

fn wave(test: &TestApp, deck: Deck) -> Rect {
    test.ctx.read_response(editor(test).wave_id(deck)).expect("a waveform").rect
}

fn pane(test: &TestApp, lane: Lane) -> Rect {
    test.ctx.read_response(editor(test).pane_id(lane)).expect("a pane").rect
}

fn key(test: &mut TestApp, key: Key, modifiers: Modifiers) -> Drawn {
    test.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
    test.frame(vec![])
}

fn button(pos: Pos2, pressed: bool, modifiers: Modifiers) -> Vec<Event> {
    vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers }]
}

/// Presses, moves by `by` in ten steps and stays there.
fn grab(test: &mut TestApp, from: Pos2, by: Vec2) -> Drawn {
    test.frame(vec![Event::PointerMoved(from)]);
    test.frame(button(from, true, Modifiers::NONE));
    for step in 1..=10 {
        test.frame(vec![Event::PointerMoved(from + by * (step as f32 / 10.0))]);
    }
    test.frame(vec![])
}

fn drag(test: &mut TestApp, from: Pos2, by: Vec2) {
    grab(test, from, by);
    test.frame(button(from + by, false, Modifiers::NONE));
    settle(test);
}

#[track_caller]
fn assert_near(a: f64, b: f64) {
    assert!((a - b).abs() < 2e-3, "{a}, not {b}");
}

/// The texts of the window, which is painted after what darkens the page, with what they are clipped to.
fn texts(drawn: &Drawn) -> Vec<(String, Rect, Rect)> {
    fn collect(shape: &Painted, clip: Rect, found: &mut Vec<(String, Rect, Rect)>) {
        match shape {
            Painted::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, clip, found)),
            Painted::Text(text) if !text.galley.text().is_empty() => {
                let rect = text.visual_bounding_rect();
                if clip.contains(rect.center()) {
                    found.push((text.galley.text().to_owned(), rect, clip));
                }
            }
            _ => {}
        }
    }
    let screen = Rect::from_min_size(Pos2::ZERO, drawn.window);
    let is_shade = |shape: &Painted| matches!(shape, Painted::Rect(rect) if rect.rect.contains_rect(screen) && rect.fill == egui::Color32::from_black_alpha(100));
    let from = drawn.shapes.iter().rposition(|clipped| is_shade(&clipped.shape)).expect("the page is darkened");
    let mut found = Vec::new();
    drawn.shapes[from..].iter().for_each(|clipped| collect(&clipped.shape, clipped.clip_rect, &mut found));
    found
}

#[track_caller]
fn assert_all_inside(drawn: &Drawn, place: &str) {
    let screen = Rect::from_min_size(Pos2::ZERO, drawn.window);
    let texts = texts(drawn);
    for (text, rect, clip) in &texts {
        assert!(screen.contains_rect(*rect), "{place}: {text:?} at {rect:?}");
        assert!(clip.expand(1.0).x_range().contains_range(rect.x_range()), "{place}: {text:?} at {rect:?} is cut off at {clip:?}");
    }
    assert!(texts.iter().any(|(text, ..)| text == "Done"), "{place}: no way out");
    assert!(!drawn.contains("use of"), "{place}: two widgets with one id");
}

trait Contains {
    fn contains_range(&self, other: egui::Rangef) -> bool;
}

impl Contains for egui::Rangef {
    fn contains_range(&self, other: egui::Rangef) -> bool {
        self.min <= other.min && other.max <= self.max
    }
}

#[test]
fn it_shows_both_songs_and_all_that_can_be_changed() {
    let mut test = opened(WINDOWS[0], [111.0, 114.0]);
    let shown: Vec<String> = texts(&settle(&mut test)).into_iter().map(|(text, ..)| text).collect();
    let wanted = [
        OLD, NEW, "Artist 31", "Artist 32", "111 BPM", "114 BPM", "6B", "7B", "First beat", "Auto", "Fade", "Blend", "Rise", "Drop", "Echo", "Length", "2", "4", "8",
        "16", "bars", "Volume", "Bass", "Filter", NOTE, "Listen", "Back to automatic", "Done",
    ];
    for text in wanted {
        assert!(shown.iter().any(|shown| shown == text), "no {text:?} in {shown:?}");
    }
}

#[test]
fn it_fits_into_every_window_in_every_design() {
    let board = read(include_str!("../../../examples/themes/board.toml")).unwrap();
    let designs = accepted_designs(100);
    assert_eq!(designs.len(), 100);
    for window in WINDOWS {
        for theme in [GLASS, FLOOD] {
            let mut test = opened(window, [111.0, 114.0]);
            test.app.cfg.theme = theme.into();
            test.wait_for_fonts();
            assert_all_inside(&settle(&mut test), &format!("{theme}, {window:?}"));
        }
        let mut test = opened(window, [111.0, 114.0]);
        for (name, design) in std::iter::once(("board", &board)).chain(designs.iter().map(|(text, design)| (text.as_str(), design))) {
            test.pick(design.clone());
            test.wait_for_fonts();
            assert_all_inside(&settle(&mut test), &format!("{window:?} in {name}"));
        }
    }
}

#[test]
fn a_low_window_folds_the_curves() {
    let mut test = opened(WINDOWS[2], [111.0, 114.0]);
    assert_eq!(wave(&test, Deck::Old).height(), 34.0);
    assert!(test.ctx.read_response(editor(&test).pane_id(Lane::Bass)).is_none());
    let window = test.window;
    let over = Rect::from_min_size(Pos2::ZERO, window).center();
    let curves = (0..40).find_map(|_| {
        let wheel = Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -30.0), modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(over), wheel]);
        let done = settle(&mut test).texts("Done").last().unwrap().top();
        test.frame(vec![]).texts("Curves").into_iter().find(|rect| rect.bottom() < done - 24.0)
    });
    test.click(curves.expect("the button can be reached").center());
    settle(&mut test);
    assert!(pane(&test, Lane::Bass).height() > 40.0);
}

#[test]
fn a_tall_window_has_higher_waveforms() {
    for (window, height) in [(430.0, 56.0), (700.0, 56.0), (780.0, 70.0), (860.0, 84.0), (1200.0, 84.0)] {
        for deck in [Deck::Old, Deck::New] {
            assert_eq!(wave(&opened(vec2(1440.0, window), [111.0, 114.0]), deck).height(), height, "in a window {window} high");
        }
    }
}

#[test]
fn waveforms_do_not_grow_into_scrolling() {
    assert_eq!(wave_height(900.0, 800.0, None), 56.0);
    assert_eq!(wave_height(900.0, 800.0, Some(800.0 - 2.0 * 60.0 - SEAM)), 60.0);
    assert_eq!(wave_height(900.0, 800.0, Some(790.0)), 56.0);
    let mut grown = 0;
    let designs = accepted_designs(40);
    for window in [vec2(480.0, 720.0), vec2(480.0, 780.0), vec2(700.0, 860.0)] {
        let mut test = opened(window, [111.0, 114.0]);
        for (name, design) in &designs {
            test.pick(design.clone());
            test.wait_for_fonts();
            let shown = texts(&settle(&mut test));
            let height = wave(&test, Deck::Old).height();
            assert!((56.0..=84.0).contains(&height), "{name}: {height}");
            let is_whole = shown.iter().any(|(text, rect, clip)| text == NOTE && rect.bottom() <= clip.bottom() + 1.0);
            assert!(height == 56.0 || is_whole, "{window:?} in {name}: {height} high, and the note is cut off");
            grown += usize::from(height > 56.0);
        }
    }
    assert!(grown > 0);
}

/// Points of a second.
fn scale(test: &TestApp) -> f64 {
    f64::from(wave(test, Deck::Old).width()) / (draft(test).mix.length + 24.0)
}

#[test]
fn a_drag_moves_the_song_from_beat_to_beat() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let (before, scale) = (draft(&test), scale(&test));
    let from = wave(&test, Deck::Old).center();
    let by = vec2((-3.3 * 0.5 * scale) as f32, 4.0);
    let drawn = grab(&mut test, from, by);
    assert_eq!(drawn.cursor, CursorIcon::Grabbing);
    test.frame(button(from + by, false, Modifiers::NONE));
    settle(&mut test);
    assert_near(draft(&test).anchor(Deck::Old), before.anchor(Deck::Old) + 3.0 * 0.5);
    assert_near(draft(&test).anchor(Deck::New), before.anchor(Deck::New));

    let from = wave(&test, Deck::New).center();
    let beat = 60.0 / 124.0;
    drag(&mut test, from, vec2((-5.2 * 0.5 * scale) as f32, 0.0));
    assert_near(draft(&test).anchor(Deck::New), before.anchor(Deck::New) + 5.0 * beat);
}

#[test]
fn a_drag_with_alt_moves_it_freely() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let (before, scale) = (draft(&test), scale(&test));
    let from = wave(&test, Deck::Old).center();
    let to = from - vec2((3.3 * 0.5 * scale) as f32, 0.0);
    test.frame(vec![Event::PointerMoved(from)]);
    test.frame(button(from, true, Modifiers::NONE));
    test.modifiers.alt = true;
    test.frame(vec![Event::PointerMoved(to)]);
    test.frame(vec![]);
    test.frame(button(to, false, Modifiers::ALT));
    assert_near(draft(&test).anchor(Deck::Old), before.anchor(Deck::Old) + 3.3 * 0.5);
}

#[test]
fn the_way_of_a_drag_does_not_matter() {
    for deck in [Deck::Old, Deck::New] {
        for by in [-61.0, 5.0, 47.0] {
            let ends = [false, true].map(|has_detour| {
                let mut test = opened(WINDOWS[0], [120.0, 124.0]);
                // on each other, but beside the beats that both songs stop at
                let moved = test.app.mix_editor.as_mut().unwrap().draft.as_mut().unwrap();
                moved.is_auto = false;
                moved.mix.leave -= 0.2;
                moved.mix.enter += (8.0 * 0.5 - 0.2) * moved.mix.tempo.speed;
                settle(&mut test);
                let from = wave(&test, deck).center();
                test.frame(vec![Event::PointerMoved(from)]);
                test.frame(button(from, true, Modifiers::NONE));
                if has_detour {
                    let before = draft(&test);
                    test.modifiers.alt = true;
                    let moves = [33.0, 420.0, -420.0, by + 5.0].map(|x| {
                        test.frame(vec![Event::PointerMoved(from + vec2(x, 0.0))]);
                        draft(&test) != before
                    });
                    assert!(moves.contains(&true), "the detour moved nothing");
                    test.modifiers.alt = false;
                }
                let to = from + vec2(by, 0.0);
                test.frame(vec![Event::PointerMoved(to)]);
                test.frame(button(to, false, Modifiers::NONE));
                settle(&mut test);
                draft(&test)
            });
            assert_eq!(ends[0], ends[1], "{deck:?} by {by}");
        }
    }
}

#[test]
fn escape_takes_the_drag_back_and_then_closes() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let before = draft(&test);
    let from = wave(&test, Deck::Old).center();
    grab(&mut test, from, vec2(-60.0, 0.0));
    assert_ne!(draft(&test), before);
    key(&mut test, Key::Escape, Modifiers::NONE);
    assert_eq!(draft(&test), before);
    // the button is still down
    test.frame(vec![Event::PointerMoved(from - vec2(90.0, 0.0))]);
    test.frame(button(from, false, Modifiers::NONE));
    assert_eq!(draft(&test), before);
    key(&mut test, Key::Escape, Modifiers::NONE);
    assert!(test.app.mix_editor.is_none());
    assert!(test.app.open_playlist.is_some(), "the page stays");
}

#[test]
fn done_and_a_click_beside_the_window_close_it() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let done = settle(&mut test).texts("Done").last().unwrap().center();
    test.click(done);
    assert!(test.app.mix_editor.is_none());
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    test.click(pos2(8.0, 450.0));
    assert!(test.app.mix_editor.is_none());
}

#[test]
fn a_kind_that_does_not_fit_says_why() {
    let mut test = opened(WINDOWS[0], [120.0, 131.0]);
    let before = draft(&test);
    let at = |drawn: &Drawn, text: &str| drawn.texts(text).last().unwrap().center();
    let blend = at(&settle(&mut test), "Blend");
    let drawn = test.click(blend);
    assert_eq!(draft(&test), before);
    assert!(drawn.contains("The tempos are 9 % apart. Blend needs 8 % or less."));

    let fade = at(&drawn, "Fade");
    test.click(fade);
    assert_eq!(draft(&test).mix.kind, Kind::Fade);
    let four = at(&settle(&mut test), "4");
    test.click(four);
    assert_eq!(draft(&test).bars, 4);
    let auto = at(&settle(&mut test), "Auto");
    test.click(auto);
    assert_eq!(draft(&test), before);

    let mut test = without_shapes(WINDOWS[0]);
    test.app.mixing.shape_arrived(31, Some(Shape { grid: None, ..shape(120.0) }));
    test.app.mixing.shape_arrived(32, Some(shape(120.0)));
    let rise = at(&settle(&mut test), "Rise");
    assert!(test.click(rise).contains("This song has no steady beat."));
}

#[test]
fn the_keys_move_a_song_and_take_it_back() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let before = draft(&test).anchor(Deck::Old);
    let id = editor(&test).wave_id(Deck::Old);
    let reached = (0..20).any(|_| {
        key(&mut test, Key::Tab, Modifiers::NONE);
        test.ctx.memory(|memory| memory.has_focus(id))
    });
    assert!(reached, "Tab does not reach the waveform");
    key(&mut test, Key::ArrowRight, Modifiers::NONE);
    let first = draft(&test);
    assert_near(first.anchor(Deck::Old), before + 0.5);
    key(&mut test, Key::ArrowLeft, Modifiers::SHIFT);
    assert_near(draft(&test).anchor(Deck::Old), before + 0.5 - 2.0);
    key(&mut test, Key::Z, Modifiers::COMMAND);
    assert_eq!(draft(&test), first);
    key(&mut test, Key::Z, Modifiers::COMMAND);
    assert!(draft(&test).is_auto);
}

#[test]
fn enter_on_a_kind_chooses_it() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    for _ in 0..40 {
        key(&mut test, Key::Tab, Modifiers::NONE);
        key(&mut test, Key::Enter, Modifiers::NONE);
        if test.app.mix_editor.as_ref().is_none_or(|editor| editor.draft().unwrap().mix.kind == Kind::Echo) {
            break;
        }
    }
    assert_eq!(draft(&test).mix.kind, Kind::Echo);
}

#[test]
fn space_listens_and_does_not_reach_the_player() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let (audio, commands, _events) = Audio::watched();
    test.app.audio = audio;
    test.app.playing = true;
    key(&mut test, Key::Space, Modifiers::NONE);
    assert_eq!(editor(&test).asked, [EditorAsk::Listen]);
    let leave = draft(&test).mix.leave;
    test.app.mix_editor.as_mut().unwrap().set_listening(Some((Some(leave - 3.0), None)));
    assert!(test.frame(vec![]).contains("Stop"));
    key(&mut test, Key::Space, Modifiers::NONE);
    assert_eq!(editor(&test).asked, [EditorAsk::Listen, EditorAsk::Stop]);
    for other in [Key::ArrowUp, Key::M, Key::ArrowRight, Key::Slash] {
        key(&mut test, other, Modifiers::NONE);
    }
    assert!(test.app.playing && commands.try_recv().is_err());
}

#[test]
fn the_buttons_answer() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let drawn = settle(&mut test);
    let first = drawn.texts("First beat");
    let listen = drawn.texts("Listen")[0];
    test.click(first[0].center());
    test.click(first[1].center());
    test.click(listen.center());
    // there is nothing to go back from yet
    let back = drawn.texts("Back to automatic")[0].center();
    test.click(back);
    assert_eq!(editor(&test).asked, [EditorAsk::FirstBeat(Deck::Old), EditorAsk::FirstBeat(Deck::New), EditorAsk::Listen]);
    let echo = drawn.texts("Echo")[0].center();
    test.click(echo);
    test.click(back);
    assert_eq!(editor(&test).asked.last(), Some(&EditorAsk::Automatic));
}

#[test]
fn a_click_does_not_reach_the_row_under_it() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let (audio, commands, _events) = Audio::watched();
    test.app.audio = audio;
    let (queue, old) = (test.app.queue.len(), wave(&test, Deck::Old));
    for pos in [old.center(), old.left_top() + vec2(20.0, -8.0)] {
        test.click(pos);
        test.click(pos);
    }
    assert!(commands.try_recv().is_err() && test.app.queue.len() == queue);
    assert_eq!(test.app.current.as_ref().unwrap().id, 2);
}

#[test]
fn an_editor_that_nobody_touches_rests() {
    for theme in [GLASS, FLOOD] {
        let mut test = opened(WINDOWS[0], [120.0, 124.0]);
        test.app.cfg.theme = theme.into();
        test.wait_for_fonts();
        (0..40).for_each(|_| drop(test.frame(vec![])));
        for _ in 0..10 {
            assert!(test.frame(vec![]).repaint >= Duration::from_millis(400), "{theme}");
        }
    }
}

#[test]
fn it_waits_for_both_shapes() {
    let mut test = without_shapes(WINDOWS[0]);
    test.app.mixing.shape_arrived(31, Some(shape(120.0)));
    let drawn = settle(&mut test);
    assert!(drawn.contains(WAITING));
    let from = wave(&test, Deck::Old).center();
    drag(&mut test, from, vec2(-80.0, 0.0));
    key(&mut test, Key::Space, Modifiers::NONE);
    for text in ["Blend", "8", "Listen", "Back to automatic", "First beat"] {
        test.click(drawn.texts(text).last().unwrap().center());
    }
    assert!(editor(&test).draft().is_none() && editor(&test).asked.is_empty());
    test.app.mixing.shape_arrived(32, Some(shape(124.0)));
    assert!(!settle(&mut test).contains(WAITING));
    assert!(draft(&test).is_auto);
    let done = drawn.texts("Done").last().unwrap().center();
    test.click(done);
    assert!(test.app.mix_editor.is_none());
}

#[test]
fn a_point_can_be_dragged_added_and_removed() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let rise = settle(&mut test).texts("Rise").last().unwrap().center();
    test.click(rise);
    settle(&mut test);
    let curve = |test: &TestApp| draft(test).curve(Deck::Old, Lane::Volume);
    let before = curve(&test);
    assert_eq!(before.points(), [(0.0, 1.0), (1.0, 0.75)]);
    let area = pane(&test, Lane::Volume);
    let from = place_in(area, Lane::Volume, (1.0, 0.75));
    let to = place_in(area, Lane::Volume, (0.8, 0.25));
    drag(&mut test, from, to - from);
    let (place, value) = curve(&test).points()[1];
    assert!((place - 0.8).abs() < 0.01 && (value - 0.25).abs() < 0.01, "{place}, {value}");
    assert!(draft(&test).has_own_curves);
    // the second song has six points already
    let new = draft(&test).curve(Deck::New, Lane::Volume);
    let on_full = place_in(area, Lane::Volume, (0.1, new.at(0.1)));
    let drawn = test.click(on_full);
    assert!(drawn.contains("Rise with curves of your own.") && drawn.contains("six points at most"));

    let on_line = place_in(area, Lane::Volume, (0.5, curve(&test).at(0.5)));
    test.press(on_line, PointerButton::Primary);
    test.step = 0.02;
    test.press(on_line, PointerButton::Primary);
    test.press(on_line, PointerButton::Primary);
    test.step = 0.1;
    assert_eq!(curve(&test).points().len(), 3);
    test.press(on_line, PointerButton::Secondary);
    assert_eq!(curve(&test).points().len(), 2);
    test.frame(vec![Event::PointerMoved(to)]);
    key(&mut test, Key::Delete, Modifiers::NONE);
    assert_eq!(curve(&test).points(), [(0.0, 1.0)]);
    for _ in 0..4 {
        key(&mut test, Key::Z, Modifiers::COMMAND);
    }
    assert_eq!(curve(&test), before);
}

#[test]
fn an_echo_has_no_curves_to_change() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let echo = settle(&mut test).texts("Echo").last().unwrap().center();
    test.click(echo);
    let drawn = settle(&mut test);
    assert!(drawn.contains("An echo is a cut, there is nothing to shape."));
    let four = texts(&drawn).into_iter().find(|(text, ..)| text == "4").unwrap().1.center();
    let before = draft(&test);
    assert!(test.click(four).contains("An echo is a cut, it has no length."));
    assert_eq!(draft(&test), before);
    let before = draft(&test);
    for lane in [Lane::Volume, Lane::Bass, Lane::Filter] {
        let area = pane(&test, lane);
        drag(&mut test, area.left_top() + vec2(8.0, 20.0), vec2(40.0, 20.0));
        test.click(area.center());
        test.click(area.center());
    }
    assert_eq!(draft(&test), before);
}

#[test]
fn beats_that_are_matched_stand_above_each_other() {
    let test = opened(WINDOWS[0], [120.0, 124.0]);
    let mix = draft(&test).mix;
    let width = wave(&test, Deck::Old).width();
    let view = View::of(&mix, 0.5, width);
    let beat = 60.0 / 124.0;
    let mut near = 0;
    for old in 0..400 {
        let x = view.x(Deck::Old, f64::from(old) * 0.5);
        if (0.0..=f64::from(width) / 2.0).contains(&x) {
            let nearest = (0..200).map(|new| (view.x(Deck::New, f64::from(new) * beat) - x).abs()).fold(f64::INFINITY, f64::min);
            let is_in_new = view.second(Deck::New, x) >= 0.0;
            assert!(!is_in_new || nearest < 0.05, "{old}: {nearest}");
            near += usize::from(is_in_new);
        }
    }
    assert!(near > 10, "{near}");
    for deck in [Deck::Old, Deck::New] {
        assert_near(view.second(deck, view.x(deck, 21.0)), 21.0);
    }
}

#[test]
fn a_beat_is_neither_too_narrow_nor_too_wide() {
    let mix = draft(&opened(WINDOWS[0], [120.0, 124.0])).mix;
    for (length, beat, width) in [(0.0, 1.5, 980.0), (64.0, 0.3, 452.0), (16.0, 0.5, 924.0)] {
        let view = View::of(&crate::transition::Mix { length, ..mix }, beat, width);
        let of_beat = view.x(Deck::Old, 50.0 + beat) - view.x(Deck::Old, 50.0);
        assert!((5.99..=28.01).contains(&of_beat), "{of_beat}");
        // the overlap is in the middle
        let ends = view.x(Deck::Old, mix.leave) + view.x(Deck::Old, mix.leave + length);
        assert_near(ends, f64::from(width));
    }
}

#[test]
fn the_window_of_another_pair_begins_anew() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let from = wave(&test, Deck::Old).center();
    drag(&mut test, from, vec2(-60.0, 0.0));
    assert!(!draft(&test).is_auto);
    test.app.open_mix_editor("Morning", &song(32), &song(31));
    settle(&mut test);
    assert!(draft(&test).is_auto);
    key(&mut test, Key::Z, Modifiers::COMMAND);
    assert!(draft(&test).is_auto);
    assert_eq!(Arc::strong_count(&test.app.open_playlist.as_ref().unwrap().tracks), 1);
}

fn undos(test: &TestApp) -> usize {
    editor(test).undo.len()
}

/// Where a point of the old song's curve is.
fn point(test: &TestApp, lane: Lane, index: usize) -> Pos2 {
    place_in(pane(test, lane), lane, draft(test).curve(Deck::Old, lane).points()[index])
}

fn choose(test: &mut TestApp, kind: &str) {
    let at = settle(test).texts(kind).last().unwrap().center();
    test.click(at);
    settle(test);
}

#[test]
fn a_tremble_or_a_long_press_changes_nothing() {
    for bpm in [[120.0, 124.0], [120.0, 131.0]] {
        let mut test = opened(WINDOWS[0], bpm);
        let before = draft(&test);
        for from in [wave(&test, Deck::Old).center(), wave(&test, Deck::New).center(), point(&test, Lane::Volume, 0)] {
            for by in [vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(-2.0, 2.0)] {
                for frames in [1, 12] {
                    test.frame(vec![Event::PointerMoved(from)]);
                    test.frame(button(from, true, Modifiers::NONE));
                    for _ in 0..frames {
                        test.frame(vec![Event::PointerMoved(from + by)]);
                    }
                    test.frame(button(from + by, false, Modifiers::NONE));
                    settle(&mut test);
                    assert_eq!(draft(&test), before, "{from:?} by {by:?}, {frames} frames");
                    assert_eq!(undos(&test), 0);
                }
            }
        }
    }
}

#[test]
fn a_drag_that_ends_in_the_frame_it_moves_in_counts() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let before = draft(&test);
    let from = wave(&test, Deck::Old).center();
    let to = from - vec2(60.0, 0.0);
    test.frame(vec![Event::PointerMoved(from)]);
    test.frame(button(from, true, Modifiers::NONE));
    test.frame(vec![Event::PointerMoved(to), button(to, false, Modifiers::NONE).remove(0)]);
    settle(&mut test);
    assert!(draft(&test).anchor(Deck::Old) > before.anchor(Deck::Old) + 1.0);
}

#[test]
fn a_drag_follows_back_to_where_it_began() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let (before, scale) = (draft(&test), scale(&test));
    let from = wave(&test, Deck::Old).center();
    test.modifiers.alt = true;
    test.frame(vec![Event::PointerMoved(from)]);
    test.frame(button(from, true, Modifiers::ALT));
    for x in [-40.0, -5.0, -2.0] {
        test.frame(vec![Event::PointerMoved(from + vec2(x, 0.0))]);
        assert_near(draft(&test).anchor(Deck::Old), before.anchor(Deck::Old) - f64::from(x) / scale);
    }
    test.frame(button(from - vec2(2.0, 0.0), false, Modifiers::ALT));
    assert_eq!(undos(&test), 1);
}

#[test]
fn a_free_drag_of_the_new_song_keeps_its_second_under_the_pointer() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let (before, scale) = (draft(&test), scale(&test));
    let speed = before.mix.tempo.speed;
    assert!(speed < 0.98 && before.mix.length > 8.0, "{before:?}");
    let from = wave(&test, Deck::New).center();
    test.modifiers.alt = true;
    drag(&mut test, from, vec2(-60.0, 0.0));
    assert_near(draft(&test).anchor(Deck::New), before.anchor(Deck::New) + 60.0 / scale * speed);
}

#[test]
fn delete_removes_the_point_under_the_pointer() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    choose(&mut test, "Rise");
    let count = |test: &TestApp, lane| draft(test).curve(Deck::Old, lane).points().len();
    let (volume, filter) = (count(&test, Lane::Volume), count(&test, Lane::Filter));
    let picked = point(&test, Lane::Volume, 1);
    test.click(picked);
    let over = point(&test, Lane::Filter, 1);
    test.frame(vec![Event::PointerMoved(over)]);
    key(&mut test, Key::Delete, Modifiers::NONE);
    assert_eq!((count(&test, Lane::Volume), count(&test, Lane::Filter)), (volume, filter - 1));

    test.click(picked);
    test.frame(vec![Event::PointerMoved(pos2(5.0, 5.0))]);
    key(&mut test, Key::Delete, Modifiers::NONE);
    assert_eq!((count(&test, Lane::Volume), count(&test, Lane::Filter)), (volume - 1, filter - 1));
}

fn another_shape() -> Shape {
    let shape = shape(120.0);
    Shape { loud_to: shape.loud_to - 1.5, grid: shape.grid.map(|grid| Grid { first: 0.5, ..grid }), ..shape }
}

#[test]
fn what_is_taken_back_to_the_automatic_one_fits_the_shapes_of_now() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let outdated = draft(&test);
    let from = wave(&test, Deck::Old).center();
    drag(&mut test, from, vec2(-60.0, 0.0));
    let own = draft(&test);
    drag(&mut test, from, vec2(-60.0, 0.0));
    test.app.mixing.shape_arrived(31, Some(another_shape()));
    settle(&mut test);
    key(&mut test, Key::Z, Modifiers::COMMAND);
    assert_eq!(draft(&test), own);
    key(&mut test, Key::Z, Modifiers::COMMAND);
    let now = Draft::automatic(&editor(&test).known.as_ref().unwrap().pair());
    assert_ne!(now, outdated);
    assert_eq!(draft(&test), now);
}

#[test]
fn a_shape_that_arrives_during_a_drag_waits_for_its_end() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let from = wave(&test, Deck::Old).center();
    let by = vec2(-60.0, 0.0);
    let known = |test: &TestApp| editor(test).known.as_ref().unwrap().shapes[0];
    grab(&mut test, from, by);
    let held = draft(&test);
    test.app.mixing.shape_arrived(31, Some(another_shape()));
    test.frame(vec![Event::PointerMoved(from + by)]);
    assert!(known(&test) == shape(120.0));
    assert_eq!(draft(&test), held);
    test.frame(button(from + by, false, Modifiers::NONE));
    settle(&mut test);
    assert!(known(&test) == another_shape());
    assert_eq!(draft(&test), held);
}

const WHY: &str = "The tempos are 9 % apart. Blend needs 8 % or less.";

#[test]
fn the_keys_reach_the_reason_of_a_refused_kind() {
    let mut test = opened(WINDOWS[0], [120.0, 131.0]);
    let before = draft(&test);
    assert!((0..40).any(|_| key(&mut test, Key::Tab, Modifiers::NONE).contains(WHY)));
    assert!(key(&mut test, Key::Enter, Modifiers::NONE).contains(WHY));
    assert_eq!(draft(&test), before);
    assert!((0..40).any(|_| key(&mut test, Key::Tab, Modifiers::NONE).contains(about(Kind::Echo))));
}

fn finger(phase: egui::TouchPhase, pos: Pos2) -> Vec<Event> {
    let mut events = vec![Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos, force: None }];
    match phase {
        egui::TouchPhase::Start => events.extend([Event::PointerMoved(pos), button(pos, true, Modifiers::NONE).remove(0)]),
        egui::TouchPhase::Move => events.push(Event::PointerMoved(pos)),
        _ => events.extend([button(pos, false, Modifiers::NONE).remove(0), Event::PointerGone]),
    }
    events
}

fn tap(test: &mut TestApp, pos: Pos2) -> Drawn {
    test.frame(finger(egui::TouchPhase::Start, pos));
    test.frame(finger(egui::TouchPhase::End, pos));
    settle(test)
}

#[test]
fn the_reason_stays_after_a_touch() {
    let mut test = opened(WINDOWS[0], [120.0, 131.0]);
    let before = draft(&test);
    let blend = settle(&mut test).texts("Blend").last().unwrap().center();
    assert!(tap(&mut test, blend).contains(WHY));
    assert_eq!(draft(&test), before);
    let beside = wave(&test, Deck::Old).center();
    assert!(!tap(&mut test, beside).contains(WHY));
}

#[test]
fn a_long_touch_removes_a_point() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    choose(&mut test, "Rise");
    let before = draft(&test);
    let at = point(&test, Lane::Volume, 1);
    test.frame(finger(egui::TouchPhase::Start, at));
    for _ in 0..12 {
        test.frame(vec![]);
    }
    assert_eq!(draft(&test).curve(Deck::Old, Lane::Volume).points(), &before.curve(Deck::Old, Lane::Volume).points()[..1]);
    let removed = draft(&test);
    // the finger is still there, on what is left
    let away = at - vec2(60.0, 0.0);
    test.frame(finger(egui::TouchPhase::Move, away));
    test.frame(finger(egui::TouchPhase::End, away));
    assert!(settle(&mut test).contains("hold it with a finger"));
    assert_eq!(draft(&test), removed);
    assert_eq!(undos(&test), 2);
    key(&mut test, Key::Z, Modifiers::COMMAND);
    assert_eq!(draft(&test), before);
}

#[test]
fn the_finger_that_removed_a_point_takes_no_other_along() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    choose(&mut test, "Rise");
    let both = *draft(&test).curve(Deck::New, Lane::Volume).points().last().unwrap();
    test.app.mix_editor.as_mut().unwrap().change(|draft, _| draft.set_point(Deck::Old, Lane::Volume, 1, both));
    settle(&mut test);
    let at = point(&test, Lane::Volume, 1);
    let before = draft(&test);
    test.frame(finger(egui::TouchPhase::Start, at));
    for _ in 0..12 {
        test.frame(vec![]);
    }
    let removed = draft(&test);
    assert_ne!(removed, before);
    for x in [10.0, 60.0] {
        test.frame(finger(egui::TouchPhase::Move, at - vec2(x, 0.0)));
    }
    test.frame(finger(egui::TouchPhase::End, at - vec2(60.0, 0.0)));
    settle(&mut test);
    assert_eq!(draft(&test), removed);
}

#[test]
fn a_dialog_above_keeps_its_keys() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    choose(&mut test, "Rise");
    let at = point(&test, Lane::Volume, 1);
    test.click(at);
    let before = draft(&test);
    test.app.dialog = Some(crate::app::Dialog::Create { text: String::new() });
    settle(&mut test);
    for (pressed, text) in [(Key::A, "a"), (Key::Space, " "), (Key::B, "b")] {
        let event = Event::Key { key: pressed, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        test.frame(vec![event, Event::Text(text.into())]);
    }
    for (pressed, modifiers) in [(Key::Delete, Modifiers::NONE), (Key::Z, Modifiers::COMMAND)] {
        key(&mut test, pressed, modifiers);
        assert_eq!(draft(&test), before, "{pressed:?}");
    }
    assert!(editor(&test).asked.is_empty(), "{:?}", editor(&test).asked);
    assert!(test.app.dialog.is_some());
}

#[test]
fn only_so_many_gestures_can_be_taken_back() {
    let mut test = opened(WINDOWS[0], [120.0, 124.0]);
    let from = wave(&test, Deck::Old).center();
    drag(&mut test, from, vec2(-60.0, 0.0));
    let mut drafts = vec![draft(&test)];
    for step in 0..60 {
        key(&mut test, if step % 2 == 0 { Key::ArrowLeft } else { Key::ArrowRight }, Modifiers::NONE);
        drafts.push(draft(&test));
    }
    assert_eq!(undos(&test), 50);
    key(&mut test, Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!((undos(&test), draft(&test)), (50, drafts[60]));
    for _ in 0..55 {
        key(&mut test, Key::Z, Modifiers::COMMAND);
    }
    assert_eq!(draft(&test), drafts[10]);
}

/// The songs 7 and 8 of an album, or with the second one 50 s long.
fn left_alone(window: Vec2, is_short: bool) -> TestApp {
    let mut test = without_shapes(window);
    let editor = test.app.mix_editor.as_mut().unwrap();
    if !is_short {
        for (song, number) in [&mut editor.old, &mut editor.new].into_iter().zip(7..) {
            song.album.as_mut().unwrap().id = 5;
            song.track_number = Some(number);
        }
    }
    give_shapes(&mut test, [120.0, 124.0]);
    if is_short {
        test.app.mixing.shape_arrived(32, Some(Shape { seconds: 50.0, loud_to: 45.0, ..shape(124.0) }));
    }
    settle(&mut test);
    test
}

#[test]
fn without_a_transition_there_is_nothing_to_move() {
    for is_short in [false, true] {
        let mut test = left_alone(WINDOWS[0], is_short);
        let before = draft(&test);
        for deck in [Deck::Old, Deck::New] {
            let from = wave(&test, deck).center();
            drag(&mut test, from, vec2(-80.0, 0.0));
        }
        for lane in [Lane::Volume, Lane::Bass, Lane::Filter] {
            let area = pane(&test, lane);
            drag(&mut test, area.left_top() + vec2(8.0, 20.0), vec2(40.0, 20.0));
        }
        let drawn = settle(&mut test);
        assert!(drawn.contains("Choose a kind to shape a transition."));
        assert!(drawn.containing("until ").is_empty() && drawn.containing("from 0:").is_empty());
        assert!(!drawn.contains(HOW_TO_MOVE));
        let four = texts(&drawn).into_iter().find(|(text, ..)| text == "4").unwrap().1.center();
        assert!(test.click(four).contains("Choose a kind first, then a length."));
        assert_eq!((draft(&test), undos(&test)), (before, 0));

        // the waveforms show what is played: the end of one and the beginning of the other
        let shown = editor(&test).shown.unwrap();
        let length = if is_short { 6.0 } else { 0.0 };
        assert_near(shown.leave, 200.0 - length);
        assert_eq!((shown.enter, shown.length), (0.0, length));

        choose(&mut test, "Fade");
        let drawn = settle(&mut test);
        assert!(!draft(&test).is_auto && drawn.contains(HOW_TO_MOVE) && !drawn.contains("Choose a kind to shape a transition."));
        assert_near(editor(&test).shown.unwrap().leave, draft(&test).mix.leave);
        let from = wave(&test, Deck::Old).center();
        let chosen = draft(&test);
        drag(&mut test, from, vec2(-80.0, 0.0));
        assert_ne!(draft(&test), chosen);
        key(&mut test, Key::Z, Modifiers::COMMAND);
        key(&mut test, Key::Z, Modifiers::COMMAND);
        assert_eq!(draft(&test), before);
    }
}

#[test]
fn it_fits_into_every_window_without_a_transition() {
    let designs = accepted_designs(20);
    for window in WINDOWS {
        for is_short in [false, true] {
            let mut test = left_alone(window, is_short);
            for (name, design) in &designs {
                test.pick(design.clone());
                test.wait_for_fonts();
                assert_all_inside(&settle(&mut test), &format!("{window:?} in {name}"));
            }
        }
    }
}

fn rects(drawn: &Drawn) -> Vec<egui::epaint::RectShape> {
    fn collect(shape: &Painted, found: &mut Vec<egui::epaint::RectShape>) {
        match shape {
            Painted::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, found)),
            Painted::Rect(rect) => found.push(rect.clone()),
            _ => {}
        }
    }
    let mut found = Vec::new();
    drawn.shapes.iter().for_each(|clipped| collect(&clipped.shape, &mut found));
    found
}

#[test]
fn another_pair_takes_nothing_over_from_the_last_one() {
    let mut test = opened(WINDOWS[2], [120.0, 124.0]);
    choose(&mut test, "Echo");
    let over = wave(&test, Deck::New).center();
    let top = wave(&test, Deck::Old).top();
    for _ in 0..5 {
        let wheel = Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -30.0), modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(over), wheel]);
    }
    settle(&mut test);
    assert!(wave(&test, Deck::Old).top() < top - 20.0);
    test.app.open_mix_editor("Morning", &song(32), &song(31));
    test.frame(vec![]);
    let drawn = test.frame(vec![]);
    let auto = drawn.texts("Auto").last().unwrap().center();
    assert!(rects(&drawn).iter().any(|shape| shape.rect.height() == 32.0 && shape.rect.contains(auto)), "the highlight glides");
    settle(&mut test);
    assert_eq!(wave(&test, Deck::Old).top(), top);
}

#[test]
fn a_refused_kind_is_greyed() {
    fn ink(shape: &Painted, wanted: &str) -> Option<egui::Color32> {
        match shape {
            Painted::Vec(shapes) => shapes.iter().find_map(|shape| ink(shape, wanted)),
            Painted::Text(text) if text.galley.text() == wanted => Some(text.galley.job.sections[0].format.color),
            _ => None,
        }
    }
    let drawn = settle(&mut opened(WINDOWS[0], [120.0, 131.0]));
    let [blend, rise, drop, fade] = ["Blend", "Rise", "Drop", "Fade"].map(|text| drawn.shapes.iter().rev().find_map(|clipped| ink(&clipped.shape, text)).unwrap());
    assert!(blend == rise && drop == fade && blend.a() < drop.a(), "{blend:?} {drop:?}");
}

#[test]
fn tab_shows_where_it_is() {
    let mut test = opened(WINDOWS[0], [120.0, 131.0]);
    let from = wave(&test, Deck::Old).center();
    let rings = |drawn: &Drawn| rects(drawn).into_iter().filter(|shape| shape.stroke.width == 2.0).map(|shape| shape.rect).collect::<Vec<_>>();
    drag(&mut test, from, vec2(-60.0, 0.0));
    assert!(rings(&settle(&mut test)).is_empty(), "a drag shows no ring");
    let found: Vec<Rect> = (0..40).flat_map(|_| rings(&key(&mut test, Key::Tab, Modifiers::NONE))).collect();
    for deck in [Deck::Old, Deck::New] {
        assert!(found.contains(&wave(&test, deck)), "{deck:?}");
    }
    let drawn = settle(&mut test);
    for text in ["First beat", "Auto", "Blend", "Echo", "2", "16", "Listen", "Done"] {
        let at = drawn.texts(text).last().unwrap().center();
        assert!(found.iter().any(|ring| ring.contains(at)), "{text}");
    }
}
