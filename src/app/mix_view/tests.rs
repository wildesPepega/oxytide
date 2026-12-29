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
    test.alt = true;
    test.frame(vec![Event::PointerMoved(to)]);
    test.frame(vec![]);
    test.frame(button(to, false, Modifiers::ALT));
    assert_near(draft(&test).anchor(Deck::Old), before.anchor(Deck::Old) + 3.3 * 0.5);
}

#[test]
fn the_way_of_a_drag_does_not_matter() {
    for deck in [Deck::Old, Deck::New] {
        for by in [-61.0, 0.0, 47.0] {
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
                    test.alt = true;
                    let moves = [33.0, 420.0, -420.0, by + 5.0].map(|x| {
                        test.frame(vec![Event::PointerMoved(from + vec2(x, 0.0))]);
                        draft(&test) != before
                    });
                    assert!(moves.contains(&true), "the detour moved nothing");
                    test.alt = false;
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
