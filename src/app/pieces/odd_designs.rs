//! Draws themes that nobody would write but the reader accepts, always the same hundred.

use std::collections::BTreeSet;

use eframe::egui::{pos2, vec2, Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, Shape, Vec2};

use super::font_texture::TEXTURE_LIMIT;
use super::page_room::tests::{changes, Change};
use super::{Drawer, Wall, WallKind};
use crate::app::settings_view::SCALES;
use crate::app::test_app::{Drawn, TestApp};
use crate::app::PlAction;
use crate::demo::home_sections;
use crate::model::{Lyrics, Playlist};
use crate::theme::parts::Element;
use crate::theme::read::{read, Design};
use crate::theme::reader::Word;
use crate::transition::TransitionMode;
use crate::ui::icons;

const SEED: u64 = 0x9e37_79b9_7f4a_7c15;
const DESIGNS_WITH_WALL: usize = 50;
const DESIGNS_SCROLLED: usize = 25;
const SIZES: &[&str] = &[
    "0", "0.4", "7.5", "44", "190", "3000", "99999", "0.001fr", "1fr", "1fr", "99999fr", "auto", "auto", "30vh", "9999vw", "50%",
    "300%", "clamp(40, 50%, 10vw)", "clamp(90vw, 5, 3vh)", "clamp(0, 300%, 620)",
];
const LENGTHS: &[&str] = &["0", "0.3", "3", "12.5", "40", "900", "5vh", "3vw", "60%", "99999"];
/// Instead of [`SIZES`] and [`LENGTHS`] in a file that is refused.
const TOO_LARGE: &[&str] = &["100001", "3e38", "1e39", "inf", "10001vw", "3e38vh", "3e38%"];
const COVERS: &[&str] = &["0", "1", "56", "620", "9999", "80%", "clamp(180, 5%, 620)", "clamp(90vw, 5, 3vh)"];
const FONTS: &[&str] = &["text", "strong", "display"];
const BUTTONS: &[&str] = &["shuffle", "previous", "next", "repeat", "like", "volume", "queue", "detail"];
const PARTS: &[&str] = &["home", "search", "playlists", "mixes", "settings", "library"];
const DRAWERS: &[Option<Drawer>] = &[None, None, Some(Drawer::Queue), Some(Drawer::Jam), Some(Drawer::Text), Some(Drawer::Credits)];
const WINDOWS: &[Vec2] = &[
    vec2(1440.0, 900.0), vec2(960.0, 600.0), vec2(3840.0, 500.0), vec2(480.0, 1400.0), vec2(300.0, 200.0), vec2(90.0, 60.0), vec2(1.0, 1.0),
];

struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % end as u64) as usize
    }

    fn one_in(&mut self, times: usize) -> bool {
        self.below(times) == 0
    }

    fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }

    fn shuffle<T>(&mut self, all: &mut [T]) {
        for i in (1..all.len()).rev() {
            all.swap(i, self.below(i + 1));
        }
    }

    /// `key = value` for some of the keys that groups and elements share.
    fn style(&mut self) -> String {
        let mut lines = String::new();
        let mut maybe = |random: &mut Self, key: &str, values: &[&str]| {
            if random.one_in(3) {
                lines += &format!("{key} = {}\n", random.pick(values));
            }
        };
        maybe(self, "align", &["\"start\"", "\"center\"", "\"end\""]);
        maybe(self, "valign", &["\"start\"", "\"center\"", "\"end\""]);
        maybe(self, "click", &["\"detail\"", "\"play\"", "\"none\""]);
        maybe(self, "drag", &["\"seek\"", "\"seek\"", "\"none\""]);
        maybe(self, "background", &["\"panel\"", "\"accent 30%\"", "\"#f0f\""]);
        maybe(self, "radius", &["0", "64"]);
        maybe(self, "border", &["0", "8"]);
        if self.one_in(3) {
            let sides = [(); 4].map(|()| format!("\"{}\"", self.pick(LENGTHS)));
            lines += &format!("padding = [{}]\n", sides.join(", "));
        }
        lines
    }

    /// `layout`, `columns` and `rows` of a grid that holds all of `names`. Nothing may measure the `fitted` ones,
    /// and the `needed` ones must have some room.
    fn grid(&mut self, names: &[String], fitted: &[String], needed: &[String]) -> String {
        let columns = 1 + self.below(4);
        let rows = names.len().div_ceil(columns) + self.below(3);
        let mut cells = vec![vec!["."; columns]; rows];
        let mut free = columns * rows;
        for (i, name) in names.iter().enumerate() {
            let spots: Vec<(usize, usize)> =
                (0..rows).flat_map(|y| (0..columns).map(move |x| (x, y))).filter(|(x, y)| cells[*y][*x] == ".").collect();
            let (x, y) = self.pick(&spots);
            let spare = free - (names.len() - i);
            let mut wide = 1;
            while x + wide < columns && cells[y][x + wide] == "." && wide <= spare && self.one_in(2) {
                wide += 1;
            }
            let mut high = 1;
            while y + high < rows && cells[y + high][x..x + wide].iter().all(|cell| *cell == ".") && wide * (high + 1) <= spare + 1 && self.one_in(2) {
                high += 1;
            }
            cells[y..y + high].iter_mut().for_each(|row| row[x..x + wide].fill(name));
            free -= wide * high;
        }
        let layout: Vec<String> = cells.iter().map(|row| row.join(" ")).collect();
        let mut text = format!("layout = \"\"\"\n{}\n\"\"\"\n", layout.join("\n"));
        let measured: Vec<&String> = names.iter().filter(|name| !fitted.contains(name)).collect();
        let is_needed = names.iter().any(|name| needed.contains(name));
        let mut allowed = SIZES.to_vec();
        allowed.retain(|size| (*size != "auto" || measured.len() == names.len()) && (*size != "0" || !is_needed));
        for (key, count) in [("columns", columns), ("rows", rows)] {
            let sizes: Vec<String> = (0..count)
                .map(|_| if !measured.is_empty() && self.one_in(6) { format!("\"auto({})\"", self.pick(&measured)) } else { format!("\"{}\"", self.pick(&allowed)) })
                .collect();
            text += &format!("{key} = [{}]\n", sizes.join(", "));
        }
        text
    }

    fn gaps(&mut self) -> String {
        ["column_gap", "row_gap"].map(|key| format!("{key} = \"{}\"\n", self.pick(LENGTHS))).concat()
    }

    /// Puts some of `names` into groups. The sections of the groups go to `sections`, and a group with something
    /// `needed` is needed as well.
    #[allow(clippy::too_many_arguments)]
    fn group(&mut self, view: &str, names: Vec<String>, fitted: &[String], needed: &mut Vec<String>, depth: usize, groups: &mut usize, sections: &mut String) -> Vec<String> {
        let mut top = Vec::new();
        let mut rest = names;
        while !rest.is_empty() {
            let taken: Vec<String> = rest.drain(..(1 + self.below(6)).min(rest.len())).collect();
            if depth == 3 || self.one_in(3) {
                top.extend(taken);
                continue;
            }
            *groups += 1;
            let name = format!("group-{groups}");
            let inner = self.group(view, taken, fitted, needed, depth + 1, groups, sections);
            if inner.iter().any(|name| needed.contains(name)) {
                needed.push(name.clone());
            }
            *sections += &format!("[{view}.{name}]\n{}{}{}", self.grid(&inner, fitted, needed), self.gaps(), self.style());
            top.push(name);
        }
        top
    }

    fn element(&mut self, view: &str, name: &str, texts: &[(f32, &str)], fitted: &[String], floods: bool) -> String {
        let is_fitted = fitted.iter().any(|fitted| fitted == name);
        let (size, font) = self.pick(texts);
        let font = if is_fitted || size <= 100.0 { self.pick(FONTS) } else { font };
        let size = if is_fitted { "\"fit\"".to_owned() } else { size.to_string() };
        let text = format!("size = {size}\nfont = \"{font}\"\ncolor = \"text 50%\"\n");
        let own = match name.split('-').next().unwrap() {
            "cover" => format!("size = \"{}\"\neffects = {}\n", self.pick(COVERS), self.one_in(2)),
            "time" if floods && self.one_in(2) => format!("{text}follow = \"flood\"\n"),
            "title" | "artist" | "time" => text,
            "nav" if self.one_in(2) => {
                let mut parts = PARTS.to_vec();
                self.shuffle(&mut parts);
                parts.truncate(1 + self.below(PARTS.len()));
                format!("style = \"text\"\nshow = {parts:?}\n")
            }
            "status" => {
                let mut notes = ["quality", "crossfade", "jam"];
                self.shuffle(&mut notes);
                // not one more to shuffle: that would draw other designs than before
                if notes[1] == "quality" {
                    notes[1] = "rate";
                }
                format!("{text}show = {:?}\n", &notes[..self.below(4)])
            }
            "lyrics" if self.one_in(2) => format!("{text}style = \"line\"\n"),
            "tabs" => format!("style = \"{}\"\n", self.pick(&["switch", "drawer"])),
            "content" => format!("rows = \"{}\"\nsize = {}\n", self.pick(&["text", "covers"]), self.pick(&[1, 25, 34, 64])),
            "controls" => {
                let mut buttons = BUTTONS.to_vec();
                self.shuffle(&mut buttons);
                buttons.truncate(self.below(BUTTONS.len() + 1));
                if name == "controls" {
                    buttons.insert(self.below(buttons.len() + 1), "play");
                }
                format!("buttons = {buttons:?}\nstyle = \"{}\"\n", self.pick(&["round", "plain"]))
            }
            _ => String::new(),
        };
        format!("[{view}.{name}]\n{own}{}", self.style())
    }

    fn view(&mut self, view: &str, floods: bool, used: &mut BTreeSet<&'static str>) -> String {
        let (mut names, other): (Vec<String>, &[Element]) = if view == "main" {
            let of_detail = &[Element::Content, Element::Relief, Element::Timeline, Element::Levels, Element::Tabs, Element::Close];
            (["content", "controls", "settings"].map(str::to_owned).into(), of_detail)
        } else {
            (Vec::new(), &[Element::Content, Element::Nav])
        };
        for (word, element) in Element::WORDS {
            let copies = if matches!(element, Element::Relief | Element::Timeline | Element::Levels) { 1 } else { 2 };
            for copy in 1..=copies {
                if !other.contains(element) && self.one_in(2) {
                    names.push(format!("{word}-{copy}"));
                    used.insert(word);
                }
            }
        }
        if names.contains(&"timeline-1".to_owned()) && !names.contains(&"levels-1".to_owned()) {
            names.push("levels-1".into());
        }
        if names.is_empty() {
            names.push("title".into());
        }
        self.shuffle(&mut names);
        let can_fit = |name: &&String| ["title", "artist", "time"].contains(&name.split('-').next().unwrap());
        let fitted: Vec<String> = names.iter().filter(can_fit).take(self.below(3)).cloned().collect();
        let large = self.pick(&[101.0, 250.0, 400.0]);
        // Large letters may come in two pairs of size and font.
        let mut texts: Vec<(f32, &str)> = [1.0, 10.5, 28.0, 100.0, large, 400.0].map(|size| (size, self.pick(FONTS))).into();
        texts.truncate(6 - fitted.len());
        let mut sections: String = names.iter().map(|name| self.element(view, name, &texts, &fitted, floods)).collect();
        let mut needed = ["content", "controls", "settings"].map(str::to_owned).to_vec();
        let top = self.group(view, names, &fitted, &mut needed, 0, &mut 0, &mut sections);
        let background = if floods { "flood" } else { self.pick(&["cover", "fluid", "accent 20%"]) };
        let padding = self.pick(LENGTHS);
        let mut text = format!("[{view}]\nbackground = \"{background}\"\npadding = \"{padding}\"\n{}{}", self.grid(&top, &fitted, &needed), self.gaps());
        if self.one_in(2) {
            text += &format!("[[{view}.narrow]]\nbelow = 700\n{}", self.grid(&top, &fitted, &needed));
        }
        text + &sections
    }

    /// `None` if the page or the play button could never get its room.
    fn design(&mut self, number: usize, used: &mut BTreeSet<&'static str>) -> Option<(String, Design)> {
        let shape = format!("[shape]\nradius = {}\ngap = {}\nborder = {}\n", self.pick(&[0, 16, 64]), self.pick(&[0, 12, 64]), self.pick(&[0, 1, 8]));
        let floods = self.one_in(2);
        let colors = if floods { "[colors]\nrecipe = \"duo\"\n" } else { "" };
        let text = format!("format = 2\nname = \"{number}\"\n{shape}{colors}{}{}", self.view("main", floods, used), self.view("detail", false, used));
        match read(&text) {
            Ok(design) => Some((text, design)),
            Err(problem) if problem.to_string().contains(" points, ") => None,
            Err(problem) => panic!("{problem} in\n{text}"),
        }
    }
}

#[track_caller]
fn check(drawn: &Drawn, design: &str) {
    for clipped in &drawn.shapes {
        if let Shape::Text(text) = &clipped.shape {
            assert!(text.pos.is_finite(), "{:?} at {:?} in\n{design}", text.galley.text(), text.pos);
        }
    }
    assert!(!drawn.contains("use of"), "two widgets with one id in\n{design}");
}

/// The first `count` of them.
pub fn accepted(count: usize) -> Vec<(String, Design)> {
    let mut random = Random(SEED);
    (0..1000).filter_map(|number| random.design(number, &mut BTreeSet::new())).take(count).collect()
}

#[test]
fn a_hundred_odd_designs_can_be_drawn() {
    let mut random = Random(SEED);
    let mut used = BTreeSet::new();
    let mut deep = 0;
    let mut squeezed = 0;
    let mut walls = 0;
    let mut accepted = 0;
    for number in 0..1000 {
        if accepted == 100 {
            break;
        }
        let Some((text, design)) = random.design(number, &mut used) else { continue };
        accepted += 1;
        deep += usize::from(text.contains("[main.group-3]"));

        let mut test = TestApp::new(WINDOWS[0]);
        test.pick(design);
        test.texture_side = random.pick(&[2048, 8192, 16384]);
        test.pixels_per_point = random.pick(&[1.0, 1.5, 2.0]);
        test.app.current.as_mut().unwrap().title = random.pick(&["Song 2", "The quick brown fox jumps over 1,234,567,890 LAZY DOGS & Ünïcödé 夜に駆ける"]).into();
        test.app.cfg.transition = TransitionMode::Crossfade;
        test.app.cfg.recent_searches = vec!["neon".into()];
        test.open_songs(40);
        test.app.home = home_sections();
        let artist = |id| crate::model::Artist { id, name: format!("An artist with a rather long name {id}"), picture: None };
        test.app.saved = (1..=30).map(|id| crate::model::Saved { added: None, list: artist(id).as_list() }).collect();
        for round in 0..6 {
            test.window = random.pick(WINDOWS);
            test.ctx.set_zoom_factor(random.pick(&SCALES).0);
            test.app.queue_open = random.one_in(2);
            test.app.now_open = random.one_in(2);
            test.app.cfg.sidebar_expanded = random.one_in(2);
            test.app.profile_menu_open = false;
            test.app.drawer = random.pick(DRAWERS);
            if round == 5 {
                test.app.current = None;
            }
            let kind = random.pick(&[WallKind::Playlists, WallKind::Mixes, WallKind::Artists]);
            test.app.wall = Wall { is_open: random.one_in(2), kind, t: random.pick(&[0.0, 0.5, 1.0]), ..Default::default() };
            test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: vec![(0.0, "Alpha".into()), (99.0, "Beta".into())] });
            let pointer = pos2(random.below(1 + test.window.x as usize) as f32, random.below(1 + test.window.y as usize) as f32);
            check(&test.press(pointer, PointerButton::Primary), &text);
            // Only now, or the click could sign out or change to the WinAMP look.
            test.app.profile_menu_open = random.one_in(3);
            check(&test.frame(vec![Event::PointerMoved(pointer)]), &text);
            walls += usize::from(test.app.rects.places.iter().any(|(name, _)| name == "wall"));
            let window = test.ctx.screen_rect().expand(0.01);
            let [page, play] = test.app.rects.needed;
            let places = [test.app.rects.settings, test.app.rects.controls, page];
            assert!(places.iter().flatten().all(|rect: &Rect| window.contains_rect(*rect)), "{places:?} not in {window:?} in\n{text}");
            assert_eq!(page.is_none(), test.app.shows_detail());
            if let (Some(page), Some(play)) = (page, play) {
                let size = test.ctx.screen_rect().size();
                let (least_page, least_play) = ((size / 2.0).min(Vec2::splat(240.0)), (size / 4.0).min(vec2(42.0, 30.0)));
                let is_enough = |rect: Rect, least: Vec2| rect.width() > least.x - 1.0 && rect.height() > least.y - 1.0;
                assert!(is_enough(page, least_page), "round {round}: the page has {page:?} in {size:?} in\n{text}");
                assert!(is_enough(play, least_play), "round {round}: play has {play:?} in {size:?} in\n{text}");
                squeezed += usize::from(test.app.rects.places != test.app.rects.unscaled);
            }
            let (full, [width, height]) = test.ctx.fonts(|fonts| (fonts.font_atlas_fill_ratio(), fonts.font_image_size()));
            assert!(full < 1.0 && width * height <= TEXTURE_LIMIT, "{full} of {width} x {height} in\n{text}");
        }
    }
    let all = Element::WORDS.iter().filter(|(_, element)| *element != Element::Content);
    let all: BTreeSet<&str> = all.map(|(word, _)| *word).collect();
    assert_eq!(used, all);
    assert_eq!(accepted, 100);
    assert!(deep > 20, "only {deep} designs have several groups");
    assert!(squeezed > 20, "only {squeezed} drawings were made smaller");
    assert!(walls > 100, "only {walls} drawings had a wall");
}

/// Turns the wheel over the wall until the tile `name` has a button to play, and answers where it is.
fn play_on_wall(test: &mut TestApp, name: &str) -> Option<Pos2> {
    let place = |name: &str| test.app.rects.places.iter().find(|(own, _)| own == name).map(|(_, place)| *place);
    let wall = place("wall")?.intersect(test.ctx.screen_rect());
    let page = test.app.rects.needed[0].or(place("content"))?.intersect(wall);
    let mut before = None;
    for _ in 0..80 {
        let drawn = test.frame(vec![]);
        if let Some(label) = drawn.texts(name).into_iter().rfind(|label| wall.contains(label.center())) {
            let drawn = test.frame(vec![Event::PointerMoved(label.center())]);
            let button = drawn.texts(icons::PLAY).into_iter().map(|play| play.center()).filter(|play| wall.contains(*play) && play.y < label.top() && play.x > label.left());
            let button = button.max_by(|a, b| a.y.total_cmp(&b.y));
            if button.is_some() && button == before {
                return button;
            }
            before = button;
            if button.is_some() {
                // The wheel scrolls on for some frames.
                (0..10).for_each(|_| drop(test.frame(vec![])));
                continue;
            }
        }
        let wheel = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -12.0), modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(page.center_bottom() - vec2(0.0, 8.0)), wheel]);
    }
    None
}

#[test]
fn in_every_odd_design_the_wall_opens_plays_and_closes() {
    let mut random = Random(SEED);
    let mut accepted = 0;
    for number in 0..1000 {
        if accepted == DESIGNS_WITH_WALL {
            break;
        }
        let Some((text, design)) = random.design(number, &mut BTreeSet::new()) else { continue };
        accepted += 1;
        let kinds = [(WallKind::Playlists, "own"), (WallKind::Mixes, "mix:own"), (WallKind::Artists, "artist:7")];
        for (window, (kind, uuid)) in [WINDOWS[0], vec2(480.0, 300.0)].into_iter().flat_map(|window| kinds.map(|kind| (window, kind))) {
            let mut test = TestApp::new(window);
            test.pick(design.clone());
            test.app.cfg.sidebar_expanded = random.one_in(2);
            let list = vec![Playlist { uuid: uuid.into(), title: "Qq".into(), ..Default::default() }];
            match kind {
                WallKind::Playlists => test.app.playlists = list,
                WallKind::Mixes => test.app.home = vec![("Mixes for you".into(), list)],
                WallKind::Artists => test.app.saved = list.into_iter().map(|list| crate::model::Saved { added: None, list }).collect(),
            }
            let settle = |test: &mut TestApp| (0..15).for_each(|_| check(&test.frame(vec![]), &text));
            settle(&mut test);
            test.app.open_wall(kind);
            settle(&mut test);
            assert!(test.app.wall.t == 1.0 && test.app.rects.places.iter().any(|(name, _)| name == "wall"), "{window:?}: no wall in\n{text}");
            let play = play_on_wall(&mut test, "Qq").unwrap_or_else(|| panic!("{window:?}: nothing to play in\n{text}"));
            check(&test.click(play), &text);
            assert!(matches!(&test.app.pending[..], [(list, PlAction::Play)] if list.uuid == uuid), "{window:?}: {play:?} does not play in\n{text}");
            let wall = test.app.rects.places.iter().find(|(name, _)| name == "wall").unwrap().1;
            let drawn = test.frame(vec![]);
            let close = drawn.containing(icons::X).into_iter().map(|close| close.center()).find(|close| wall.contains(*close));
            test.click(close.unwrap_or_else(|| panic!("{window:?}: nothing closes the wall in\n{text}")));
            settle(&mut test);
            assert!(!test.app.wall.is_open && test.app.wall.t == 0.0, "{window:?}: it stays open in\n{text}");
        }
    }
    assert_eq!(accepted, DESIGNS_WITH_WALL);
}

/// The same design with lines to seek on and groups that get smaller. `None` if it has no such group.
fn shrinking(random: &mut Random, text: &str) -> Option<String> {
    const LOW: &[&str] = &["0", "0", "0.001", "7.5", "44", "3vh", "clamp(0, 5vw, 60)", "190"];
    let (mut out, mut section, mut has_group) = (String::new(), "", false);
    for line in text.lines() {
        if line.starts_with('[') {
            section = line;
        }
        out += &format!("{line}\n");
        if line.starts_with("[main.seek") || line.starts_with("[detail.seek") {
            out += "style = \"line\"\n";
        }
        let rows = line.strip_prefix("rows = [\"").and_then(|rows| rows.strip_suffix("\"]"));
        if let Some(rows) = rows.filter(|_| section.starts_with("[main.group")) {
            // No list is long enough for what a row of 99999 points would give up.
            let is_fixed = |size: &str| !["fr", "auto", "%", "9999"].iter().any(|word| size.contains(word));
            let rows: Vec<&str> = rows.split("\", \"").map(|size| if is_fixed(size) && !random.one_in(4) { random.pick(LOW) } else { size }).collect();
            out += &format!("rows_scrolled = {rows:?}\n");
            has_group = true;
        }
    }
    has_group.then_some(out)
}

#[test]
fn odd_designs_can_be_scrolled_and_dragged() {
    let mut random = Random(SEED);
    let (mut accepted, mut smaller, mut drags) = (0, 0, 0);
    for number in 0..1000 {
        if accepted == DESIGNS_SCROLLED {
            break;
        }
        let Some((text, _)) = random.design(number, &mut BTreeSet::new()) else { continue };
        let Some(text) = shrinking(&mut random, &text) else { continue };
        let design = match read(&text) {
            Ok(design) => design,
            Err(problem) => {
                let problem = problem.to_string();
                assert!(problem.contains(" points, ") || problem.contains("size 0"), "{problem} in\n{text}");
                continue;
            }
        };
        accepted += 1;
        for window in [WINDOWS[0], vec2(650.0, 500.0), vec2(300.0, 200.0), vec2(1.0, 1.0)] {
            let mut test = TestApp::new(window);
            test.pick(design.clone());
            test.step = 1.0 / 32.0;
            test.open_songs(400);
            (0..15).for_each(|_| check(&test.frame(vec![]), &text));
            let at_rest = test.app.rects.places.clone();
            let page = test.app.rects.needed[0].unwrap_or_else(|| panic!("{window:?}: no page in\n{text}"));
            test.frame(vec![Event::PointerMoved(page.intersect(test.ctx.screen_rect()).center())]);
            let turn = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -5.0), modifiers: Modifiers::NONE };
            check(&test.frame(vec![turn; 60]), &text);
            (0..15).for_each(|_| check(&test.frame(vec![]), &text));
            smaller += usize::from(test.app.rects.places != at_rest);
            if window.x > 600.0 {
                let [page, play] = test.app.rects.needed;
                assert!(page.is_some_and(|page| page.height() > 100.0) && play.is_some_and(|play| play.height() > 28.0), "{window:?}: {page:?}, {play:?} in\n{text}");
            }
            let line = test.app.seek_line.as_ref().map(|line| pos2(window.x / 2.0, line.y));
            let from = line.unwrap_or(pos2(random.below(1 + window.x as usize) as f32, random.below(1 + window.y as usize) as f32));
            let to = from + vec2(90.0, 3.0);
            let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            for events in [vec![Event::PointerMoved(from)], vec![button(from, true)], vec![Event::PointerMoved(to)], vec![]] {
                check(&test.frame(events), &text);
            }
            drags += usize::from(test.app.scrubbing);
            check(&test.frame(vec![button(to, false)]), &text);
        }
    }
    assert_eq!(accepted, DESIGNS_SCROLLED);
    assert!(smaller > 20, "only {smaller} drawings got smaller");
    assert!(drags > 10, "only {drags} drags moved the song");
}

#[test]
fn odd_designs_with_one_number_too_large_are_refused() {
    let mut random = Random(SEED);
    let mut refused = 0;
    for number in 0..400 {
        let Some((text, _)) = random.design(number, &mut BTreeSet::new()) else { continue };
        let sizes: Vec<(usize, &str)> = text.match_indices("\"99999\"").collect();
        if sizes.is_empty() {
            continue;
        }
        let (at, old) = random.pick(&sizes);
        let value = random.pick(TOO_LARGE);
        let changed = format!("{}\"{value}\"{}", &text[..at], &text[at + old.len()..]);
        let line = text[..at].lines().count();
        let problem = read(&changed).unwrap_err().to_string();
        assert!(problem.starts_with(&format!("line {line}: \"{value}\" is too large, ")), "{problem} in\n{changed}");
        refused += 1;
    }
    assert!(refused > 50, "only {refused} designs had a number to change");
}

#[test]
fn odd_designs_do_not_jump_while_the_window_gets_smaller() {
    let mut random = Random(SEED);
    let mut squeezed = 0;
    for number in 0..400 {
        let Some((text, design)) = random.design(number, &mut BTreeSet::new()) else { continue };
        for state in 0..4 {
            let mut test = TestApp::new(WINDOWS[0]);
            test.pick(design.clone());
            [test.app.queue_open, test.app.cfg.sidebar_expanded] = [1, 2].map(|bit| state & bit != 0);
            let (from, other) = (random.pick(&[420, 640, 860, 1100]), random.pick(&[300.0, 480.0, 650.0]));
            let is_width = random.one_in(2);
            let windows = (0..40).map(|step| (from - step) as f32).map(|length| if is_width { vec2(length, other) } else { vec2(other, length) });
            for Change { window, name, size, unscaled, buttons } in changes(&mut test, windows) {
                let most = Vec2::splat(6.0) + unscaled + vec2(buttons, 0.0);
                assert!(size.x.abs() <= most.x && size.y.abs() <= most.y, "{name} by {size:?} in {window:?}, state {state}, in\n{text}");
            }
            squeezed += usize::from(test.app.rects.needed[0].is_some_and(|page| page.width() < 241.0 || page.height() < 241.0));
        }
    }
    assert!(squeezed > 100, "only {squeezed} drawings were made smaller");
}
