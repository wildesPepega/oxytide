//! Draws themes that nobody would write but the reader accepts, always the same hundred.

use std::collections::BTreeSet;
use std::sync::Arc;

use eframe::egui::{pos2, vec2, Event, PointerButton, Rect, Shape, Vec2};

use crate::app::settings_view::SCALES;
use crate::app::test_app::{Drawn, TestApp};
use crate::model::Lyrics;
use crate::theme::parts::Element;
use crate::theme::read::{read, Design};
use crate::theme::reader::{words_of, Word};
use crate::transition::TransitionMode;

const SEED: u64 = 0x9e37_79b9_7f4a_7c15;
const SIZES: &[&str] = &[
    "0", "0.4", "7.5", "44", "190", "3000", "1e30", "0.001fr", "1fr", "1fr", "1000fr", "auto", "auto", "30vh", "250vw", "50%",
    "300%", "clamp(40, 50%, 10vw)", "clamp(90vw, 5, 3vh)", "clamp(0, 300%, 620)",
];
const LENGTHS: &[&str] = &["0", "0.3", "3", "12.5", "40", "900", "5vh", "3vw", "60%", "1e30"];
const COVERS: &[&str] = &["0", "1", "56", "620", "9999", "80%", "clamp(180, 5%, 620)", "clamp(90vw, 5, 3vh)"];
const BUTTONS: &[&str] = &["shuffle", "previous", "next", "repeat", "like", "volume", "queue"];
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
        maybe(self, "background", &["\"panel\"", "\"accent 30%\"", "\"#f0f\""]);
        maybe(self, "radius", &["0", "64"]);
        maybe(self, "border", &["0", "8"]);
        if self.one_in(3) {
            let sides = [(); 4].map(|()| format!("\"{}\"", self.pick(LENGTHS)));
            lines += &format!("padding = [{}]\n", sides.join(", "));
        }
        lines
    }

    /// `layout`, `columns`, `rows` and the gaps of a grid that holds all of `names`.
    fn grid(&mut self, names: &[String]) -> String {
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
        for (key, count) in [("columns", columns), ("rows", rows)] {
            let sizes: Vec<String> = (0..count)
                .map(|_| if self.one_in(6) { format!("\"auto({})\"", names[self.below(names.len())]) } else { format!("\"{}\"", self.pick(SIZES)) })
                .collect();
            text += &format!("{key} = [{}]\n", sizes.join(", "));
        }
        text
    }

    fn gaps(&mut self) -> String {
        ["column_gap", "row_gap"].map(|key| format!("{key} = \"{}\"\n", self.pick(LENGTHS))).concat()
    }

    /// Puts some of `names` into groups. The sections of the groups go to `sections`.
    fn group(&mut self, view: &str, names: Vec<String>, depth: usize, groups: &mut usize, sections: &mut String) -> Vec<String> {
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
            let inner = self.group(view, taken, depth + 1, groups, sections);
            *sections += &format!("[{view}.{name}]\n{}{}{}", self.grid(&inner), self.gaps(), self.style());
            top.push(name);
        }
        top
    }

    fn element(&mut self, view: &str, name: &str, texts: &[f32]) -> String {
        let own = match name.split('-').next().unwrap() {
            "cover" => format!("size = \"{}\"\neffects = {}\n", self.pick(COVERS), self.one_in(2)),
            "title" | "artist" | "time" | "status" => {
                format!("size = {}\nfont = \"{}\"\ncolor = \"text 50%\"\n", self.pick(texts), self.pick(&["text", "strong", "display"]))
            }
            "controls" => {
                let mut buttons = BUTTONS.to_vec();
                self.shuffle(&mut buttons);
                buttons.truncate(self.below(BUTTONS.len() + 1));
                if name == "controls" {
                    buttons.insert(self.below(buttons.len() + 1), "play");
                }
                format!("buttons = {buttons:?}\n")
            }
            _ => String::new(),
        };
        format!("[{view}.{name}]\n{own}{}", self.style())
    }

    fn view(&mut self, view: &str, used: &mut BTreeSet<&'static str>) -> String {
        let (mut names, other): (Vec<String>, &[Element]) = if view == "main" {
            (["content", "controls", "settings"].map(str::to_owned).into(), &[Element::Content, Element::Tabs, Element::Close])
        } else {
            (Vec::new(), &[Element::Content, Element::Nav])
        };
        for (word, element) in Element::WORDS {
            for copy in 1..=2 {
                if !other.contains(element) && self.one_in(2) {
                    names.push(format!("{word}-{copy}"));
                    used.insert(word);
                }
            }
        }
        if names.is_empty() {
            names.push("title".into());
        }
        self.shuffle(&mut names);
        let texts = [1.0, 10.5, 28.0, 100.0, self.pick(&[101.0, 250.0]), 400.0];
        let mut sections: String = names.iter().map(|name| self.element(view, name, &texts)).collect();
        let top = self.group(view, names, 0, &mut 0, &mut sections);
        let background = self.pick(&["cover", "fluid", "accent 20%"]);
        let padding = self.pick(LENGTHS);
        let mut text = format!("[{view}]\nbackground = \"{background}\"\npadding = \"{padding}\"\n{}{}", self.grid(&top), self.gaps());
        if self.one_in(2) {
            text += &format!("[[{view}.narrow]]\nbelow = 700\n{}", self.grid(&top));
        }
        text + &sections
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

#[test]
fn a_hundred_odd_designs_can_be_drawn() {
    let mut random = Random(SEED);
    let mut used = BTreeSet::new();
    let mut deep = 0;
    for number in 0..100 {
        let shape = format!("[shape]\nradius = {}\ngap = {}\nborder = {}\n", random.pick(&[0, 16, 64]), random.pick(&[0, 12, 64]), random.pick(&[0, 1, 8]));
        let text = format!("format = 2\nname = \"{number}\"\n{shape}{}{}", random.view("main", &mut used), random.view("detail", &mut used));
        let design: Design = read(&text).unwrap_or_else(|problem| panic!("{problem} in\n{text}"));
        deep += usize::from(text.contains("[main.group-3]"));

        let mut test = TestApp::new(WINDOWS[0]);
        test.app.design = Arc::new(design);
        test.app.cfg.transition = TransitionMode::Crossfade;
        test.app.cfg.recent_searches = vec!["neon".into()];
        test.open_songs(40);
        for round in 0..6 {
            test.window = random.pick(WINDOWS);
            test.ctx.set_zoom_factor(random.pick(&SCALES).0);
            test.app.queue_open = random.one_in(2);
            test.app.now_open = random.one_in(2);
            test.app.cfg.sidebar_expanded = random.one_in(2);
            if round == 5 {
                test.app.current = None;
            }
            test.app.lyrics = Some(Lyrics { plain: String::new(), synced: vec![(0.0, "Alpha".into()), (99.0, "Beta".into())] });
            let pointer = pos2(random.below(1 + test.window.x as usize) as f32, random.below(1 + test.window.y as usize) as f32);
            check(&test.press(pointer, PointerButton::Primary), &text);
            check(&test.frame(vec![Event::PointerMoved(pointer)]), &text);
            let window = test.ctx.screen_rect().expand(0.01);
            let places = [test.app.rects.settings, test.app.rects.controls];
            assert!(places.iter().flatten().all(|rect: &Rect| window.contains_rect(*rect)), "{places:?} not in {window:?} in\n{text}");
        }
    }
    let all: BTreeSet<&str> = words_of::<Element>().filter(|word| *word != "content").collect();
    assert_eq!(used, all);
    assert!(deep > 20, "only {deep} designs have several groups");
}
