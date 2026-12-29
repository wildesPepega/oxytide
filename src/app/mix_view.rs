//! The editor for the transition between two songs of a list.

use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    self, lerp, pos2, vec2, Align, Align2, Color32, CursorIcon, EventFilter, FontId, Galley, Id, Key, Layout, Mesh, Modifiers, Painter, PointerButton,
    Pos2, Rangef, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextFormat, Ui, Vec2,
};

use super::mixing::LeftAlone;
use super::pieces::timeline::{strip, Inks, BAND};
use super::settings_kit::note;
use super::App;
use crate::beat::{Grid, Shape};
use crate::envelope::{Envelope, Store};
use crate::model::{format_duration, Track};
use crate::theme::{color, look};
use crate::timeline::share_of_way;
use crate::transition::edit::{camelot, Deck, Draft, Lane, Pair, Refused, LENGTHS};
use crate::transition::own::{Length, Own};
use crate::transition::{key_of, Curve, Kind, Mix, Side, Tempo};
use crate::ui::{self, icons};

const DECKS: [Deck; 2] = [Deck::Old, Deck::New];
const LANES: [(Lane, &str); 3] = [(Lane::Volume, "Volume"), (Lane::Bass, "Bass"), (Lane::Filter, "Filter")];
/// The first one stands for the automatic transition.
const KINDS: [(&str, Option<Kind>); 6] = [
    ("Auto", None),
    ("Fade", Some(Kind::Fade)),
    ("Blend", Some(Kind::Blend)),
    ("Rise", Some(Kind::Rise)),
    ("Drop", Some(Kind::Drop)),
    ("Echo", Some(Kind::Echo)),
];
/// Gestures that can be taken back.
const UNDOS: usize = 50;
/// Seconds that the waveforms show beside the overlap, on both sides together.
const BESIDE: f64 = 24.0;
/// How wide a beat of the old song can be.
const BEAT: RangeInclusive<f64> = 6.0..=28.0;
/// Below this height of the window everything is lower, and the curves are folded.
const LOW: f32 = 430.0;
/// How wide the end of a lane is that holds its grip.
const GRIP: f32 = 42.0;
/// Of a waveform, unless the window is low or has room for more.
const HEIGHT: f32 = 56.0;
/// Between the two waveforms. The lines of the beats cross it.
const SEAM: f32 = 2.0;
/// From one bar of a waveform to the next, about.
const BAR: f64 = 3.6;
/// How fast the waveforms get to a new place, as [`share_of_way`] takes it, and how fast they follow a free drag.
const GLIDE: f32 = 18.0;
const FOLLOW: f32 = 60.0;
/// How far the pointer goes from where it was pressed before anything moves.
const TREMBLE: f32 = 4.0;
/// How far from a point or a line of a pane the pointer still means it.
const NEAR: f32 = 12.0;
/// Where the volume as recorded lies in its pane. What is louder shares the rest.
const FULL: f32 = 0.78;

const HOW_TO_MOVE: &str = "Drag a song to move it. It stops at its beats, with Alt it moves freely.";
const HOW_TO_SHAPE: &str = "Drag a point to change a curve. Double-click a line to add a point, right-click a point to remove it.";
const HOW_TO_TOUCH: &str = "Drag a point to change a curve. Tap a line twice to add a point. To remove a point, hold it with a finger.";
const FULL_LINE: &str = "six points at most";
const NO_CURVES: &str = "An echo is a cut, there is nothing to shape.";
const NO_LENGTH: &str = "An echo is a cut, it has no length.";
const CHOOSE_TO_SHAPE: &str = "Choose a kind to shape a transition.";
const CHOOSE_FIRST: &str = "Choose a kind first, then a length.";
const NOTE: &str = "Kept on this computer. TIDAL has no place for transitions, so others do not hear them.";
const WAITING: &str = "Finding the beat of both songs…";
const OTHER_LENGTH: &str = "One of these songs has another length now, so your transition is not used any more.";
const FIRST_BEAT: &str = "Moves the bars of this song by one beat, for songs where Oxytide counted wrong.";

pub struct MixEditor {
    pub list: String,
    pub old: Track,
    pub new: Track,
    known: Option<Known>,
    /// What was made for this pair before, until both shapes tell whether it still fits.
    kept: Option<Own>,
    draft: Option<Draft>,
    /// Why Listen is off, and why there is no shape of a song.
    silence: Option<&'static str>,
    troubles: [Option<&'static str>; 2],
    undo: Vec<Draft>,
    drag: Option<Drag>,
    shown: Option<View>,
    shows_curves: bool,
    /// How high everything but the waveforms was in the last frame.
    rest: Option<f32>,
    /// The keys were used last, not the pointer.
    is_by_keys: bool,
    /// A long touch has removed a point, and the finger is still there.
    is_spent: bool,
    /// The greyed segment that was clicked last: whether it is a length, and which.
    asked_about: Option<(bool, usize)>,
    /// The point that was touched last.
    picked: Option<(Deck, Lane, usize)>,
    /// Seconds after the beginning of the overlap that are heard, and when that was.
    heard: Option<(f64, Instant)>,
    /// From the keys, which are read before the window is drawn.
    ask: Option<EditorAsk>,
    #[cfg(test)]
    pub asked: Vec<EditorAsk>,
}

/// What the window asks of the app.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EditorAsk {
    Listen,
    Stop,
    Automatic,
    FirstBeat(Deck),
    Closed,
}

/// What the choice of a transition depends on.
struct Known {
    shapes: [Shape; 2],
    keys: [Option<(u8, bool)>; 2],
    sung: [Vec<(f64, f64)>; 2],
    fallback: f32,
    /// What these songs get as long as the user chooses nothing, if Oxytide makes no transition for them.
    alone: Option<LeftAlone>,
    news: (u64, u64),
}

impl Known {
    fn pair(&self) -> Pair<'_> {
        let [old, new] = [0, 1].map(|i| Side { shape: &self.shapes[i], key: self.keys[i], sung: &self.sung[i] });
        Pair { old, new, fallback: self.fallback }
    }

    fn beat(&self) -> f64 {
        self.shapes[0].grid.map_or(0.5, |grid| grid.beat)
    }
}

struct Drag {
    before: Draft,
    pressed: Pos2,
    /// The pointer has gone further than [`TREMBLE`] once.
    has_moved: bool,
    grab: Grab,
}

#[derive(Clone, Copy)]
enum Grab {
    /// And what the pointer saw there.
    Song { deck: Deck, view: View },
    /// How far beside the point it was taken.
    Point { deck: Deck, lane: Lane, index: usize, beside: Vec2 },
}

/// Where the seconds of both songs are on the axis of what is heard. The overlap is in the middle.
#[derive(Clone, Copy)]
struct View {
    width: f64,
    leave: f64,
    enter: f64,
    length: f64,
    tempo: Tempo,
    /// Points of a second.
    scale: f64,
}

impl View {
    /// `beat`: the seconds of one in the old song.
    fn of(mix: &Mix, beat: f64, width: f32) -> Self {
        let width = f64::from(width.max(1.0));
        let scale = (width / (mix.length + BESIDE)).clamp(BEAT.start() / beat, BEAT.end() / beat);
        Self { width, leave: mix.leave, enter: mix.enter, length: mix.length, tempo: mix.tempo, scale }
    }

    fn begin(&self) -> f64 {
        (self.width - self.length * self.scale) / 2.0
    }

    fn x_of(&self, heard: f64) -> f64 {
        self.begin() + heard * self.scale
    }

    fn heard_at(&self, x: f64) -> f64 {
        (x - self.begin()) / self.scale
    }

    fn heard(&self, deck: Deck, second: f64) -> f64 {
        match deck {
            Deck::Old => second - self.leave,
            Deck::New => self.tempo.heard(second - self.enter),
        }
    }

    fn x(&self, deck: Deck, second: f64) -> f64 {
        self.x_of(self.heard(deck, second))
    }

    fn second(&self, deck: Deck, x: f64) -> f64 {
        match deck {
            Deck::Old => self.leave + self.heard_at(x),
            Deck::New => self.enter + self.tempo.passed(self.heard_at(x)),
        }
    }

    /// Goes a share of the way to `goal`. Whether there is some left.
    fn step(&mut self, goal: &Self, share: f32) -> bool {
        self.width = goal.width;
        let mut is_there = true;
        let values = [
            (&mut self.leave, goal.leave),
            (&mut self.enter, goal.enter),
            (&mut self.length, goal.length),
            (&mut self.tempo.speed, goal.tempo.speed),
            (&mut self.tempo.hold, goal.tempo.hold),
            (&mut self.tempo.glide, goal.tempo.glide),
            (&mut self.scale, goal.scale),
        ];
        for (value, goal) in values {
            *value += (goal - *value) * f64::from(share);
            is_there &= (goal - *value).abs() < 1e-3;
        }
        if is_there {
            *self = *goal;
        }
        !is_there
    }
}

/// Of one waveform. It only takes more than [`HEIGHT`] of the `room` that the `rest` of the content leaves.
fn wave_height(window: f32, room: f32, rest: Option<f32>) -> f32 {
    if window < LOW {
        return 34.0;
    }
    let fitting = rest.map_or(HEIGHT, |rest| ((room - rest - SEAM) / 2.0).max(HEIGHT));
    egui::remap_clamp(window, 700.0..=860.0, HEIGHT..=84.0).min(fitting)
}

/// How high a value lies in its pane, 0 to 1.
fn height_of(lane: Lane, value: f32) -> f32 {
    match lane {
        Lane::Volume if value <= 1.0 => value * FULL,
        Lane::Volume => FULL + (value - 1.0) * (1.0 - FULL),
        Lane::Bass => value,
        Lane::Filter => (value + 1.0) / 2.0,
    }
}

fn value_at(lane: Lane, height: f32) -> f32 {
    match lane {
        Lane::Volume if height <= FULL => height / FULL,
        Lane::Volume => 1.0 + (height - FULL) / (1.0 - FULL),
        Lane::Bass => height,
        Lane::Filter => height * 2.0 - 1.0,
    }
}

/// The part of a pane between the outermost points.
fn inside(area: Rect) -> Rect {
    area.shrink2(vec2(10.0_f32.min(area.width() / 4.0), 10.0_f32.min(area.height() / 4.0)))
}

fn place_in(area: Rect, lane: Lane, (place, value): (f32, f32)) -> Pos2 {
    let area = inside(area);
    pos2(area.left() + place * area.width(), area.bottom() - height_of(lane, value) * area.height())
}

fn point_at(area: Rect, lane: Lane, pos: Pos2) -> (f32, f32) {
    let area = inside(area);
    ((pos.x - area.left()) / area.width().max(1.0), value_at(lane, (area.bottom() - pos.y) / area.height().max(1.0)))
}

/// What is heard of a value.
fn told(lane: Lane, value: f32) -> String {
    let hertz = |hertz: f32| if hertz >= 1000.0 { format!("{:.1} kHz", hertz / 1000.0) } else { format!("{:.0} Hz", (hertz / 10.0).round() * 10.0) };
    match lane {
        Lane::Volume | Lane::Bass => format!("{:.0} %", value * 100.0),
        Lane::Filter if value > 0.01 => format!("above {}", hertz(20.0 * 60.0_f32.powf(value))),
        Lane::Filter if value < -0.01 => format!("below {}", hertz(17_500.0 * 50.0_f32.powf(value))),
        Lane::Filter => "open".to_owned(),
    }
}

fn about(kind: Kind) -> &'static str {
    match kind {
        Kind::Fade => "One song fades out while the other one fades in, on the beat where the tempo allows it.",
        Kind::Blend => "The beats lie on each other, and the bass changes hands in the middle.",
        Kind::Rise => "The beats lie on each other. The first song loses its low end while the second one opens up.",
        Kind::Drop => "The second song begins under the first one, which stops when the second one gets loud.",
        Kind::Echo => "The first song stops and rings out, and the second one starts.",
        Kind::Crossfade => "One song fades out while the other one fades in.",
    }
}

fn why_not(refused: Refused, kind: &str) -> String {
    match refused {
        Refused::NoBeat => "This song has no steady beat.".to_owned(),
        // 8.04 % would read as if it fitted
        Refused::TempoApart(percent) if percent < 8.5 => format!("The tempos are {:.1} % apart. {kind} needs 8 % or less.", percent.max(8.1)),
        Refused::TempoApart(percent) => format!("The tempos are {percent:.0} % apart. {kind} needs 8 % or less."),
        Refused::NoRoom => "There is no room for this here.".to_owned(),
    }
}

fn of_auto(draft: &Draft) -> String {
    if !draft.is_auto {
        return "What Oxytide chooses for these two songs.".to_owned();
    }
    let kind = draft.mix.kind;
    let name = KINDS.iter().find(|(_, other)| *other == Some(kind)).map_or("a crossfade", |(name, _)| name);
    format!("Oxytide chose {name}. {}", about(kind))
}

/// One line that ends in "…" where the room does.
fn line(painter: &Painter, text: &str, font: FontId, color: Color32, room: f32) -> std::sync::Arc<Galley> {
    let mut job = LayoutJob::single_section(text.replace(char::is_control, " "), TextFormat::simple(font, color));
    job.wrap = TextWrapping::truncate_at_width(room.max(0.0));
    painter.layout_job(job)
}

/// What the waveforms and the curves lie on. Black would be a muddy grey in a light window.
fn band() -> Color32 {
    let l = look();
    if color::luminance(l.panel_solid) > 0.4 { l.text.gamma_multiply(0.07) } else { BAND }
}

/// Of the old and the new song, on what the waveforms and the curves lie on.
fn inks() -> [Color32; 2] {
    let l = look();
    let ground = l.panel_solid.blend(band());
    Inks::new().bars.map(|ink| l.ink(ink, ground))
}

impl MixEditor {
    /// `None` until both shapes are there.
    pub fn draft(&self) -> Option<Draft> {
        self.draft
    }

    /// The draft is not what is played: these songs get no transition unless the user chooses one.
    pub(super) fn left_alone(&self) -> Option<LeftAlone> {
        self.known.as_ref()?.alone.filter(|_| self.draft.is_some_and(|draft| draft.is_auto))
    }

    /// Why there is nothing to shape.
    fn why_no_curves(&self) -> Option<&'static str> {
        if self.left_alone().is_some() {
            Some(CHOOSE_TO_SHAPE)
        } else {
            self.draft.filter(|draft| draft.mix.length <= 0.0).map(|_| NO_CURVES)
        }
    }

    /// The lengths of both songs.
    pub fn seconds(&self) -> Option<[f64; 2]> {
        self.known.as_ref().map(|known| known.shapes.map(|shape| shape.seconds))
    }

    pub fn grid(&self, deck: Deck) -> Option<Grid> {
        self.known.as_ref()?.shapes[usize::from(deck == Deck::New)].grid
    }

    pub fn go_automatic(&mut self) {
        self.picked = None;
        self.change(|draft, pair| *draft = Draft::automatic(pair));
    }

    /// The seconds of the old and the new song that are heard now. `None`: nothing plays.
    pub fn set_listening(&mut self, at: Option<(Option<f64>, Option<f64>)>) {
        let mix = self.draft.map(|draft| draft.mix);
        let heard = at.zip(mix).and_then(|((old, new), mix)| old.map(|at| at - mix.leave).or_else(|| Some(mix.tempo.heard(new? - mix.enter))));
        let Some(heard) = heard else {
            // nothing sounds yet, or no longer
            self.heard = at.map(|_| self.heard.unwrap_or((f64::NEG_INFINITY, Instant::now())));
            return;
        };
        let expected = self.heard_now().filter(|expected| (heard - expected).abs() < 0.15);
        // the reports come a little early or late, and the line would tremble
        self.heard = Some((expected.map_or(heard, |expected| expected + (heard - expected) * 0.1), Instant::now()));
    }

    fn heard_now(&self) -> Option<f64> {
        self.heard.map(|(at, since)| at + since.elapsed().as_secs_f64())
    }

    fn listen(&self) -> EditorAsk {
        if self.heard.is_some() { EditorAsk::Stop } else { EditorAsk::Listen }
    }

    fn id(&self) -> Id {
        Id::new(("mix_editor", &self.list, self.old.id, self.new.id))
    }

    fn wave_id(&self, deck: Deck) -> Id {
        self.id().with(("wave", deck == Deck::Old))
    }

    fn pane_id(&self, lane: Lane) -> Id {
        self.id().with(("pane", lane as u8))
    }

    fn remember(&mut self, before: Draft) {
        if self.draft != Some(before) {
            self.undo.push(before);
            let surplus = self.undo.len().saturating_sub(UNDOS);
            self.undo.drain(..surplus);
        }
    }

    /// One gesture.
    fn change(&mut self, change: impl FnOnce(&mut Draft, &Pair)) {
        if let (Some(known), Some(draft)) = (&self.known, &mut self.draft) {
            let before = *draft;
            change(draft, &known.pair());
            self.remember(before);
        }
    }

    /// Whether what was grabbed follows the pointer by now.
    fn follows(&mut self, pos: Pos2) -> bool {
        let Some(drag) = &mut self.drag else { return false };
        drag.has_moved |= drag.pressed.distance(pos) >= TREMBLE;
        drag.has_moved
    }

    fn end_drag(&mut self) {
        if let Some(drag) = self.drag.take() {
            self.remember(drag.before);
        }
    }

    /// `false`: the transition that was kept is for songs of other lengths.
    fn learn(&mut self, known: Known) -> bool {
        let kept = self.kept.take();
        let [old, new] = known.shapes.map(|shape| Length::Measured(shape.seconds));
        let fitting = kept.as_ref().filter(|own| own.fits(old, new));
        let is_fitting = kept.is_some() == fitting.is_some();
        // what was changed by hand stays
        if self.draft.is_none_or(|draft| draft.is_auto) {
            self.draft = Some(fitting.map_or_else(|| Draft::automatic(&known.pair()), Draft::from));
        }
        self.known = Some(known);
        is_fitting
    }

    fn song_line(&mut self, ui: &mut Ui, deck: Deck, ink: Color32) -> bool {
        let l = look();
        let size = vec2(ui.available_width(), 30.0);
        let row = Layout::right_to_left(Align::Center);
        let track = if deck == Deck::Old { &self.old } else { &self.new };
        let shape = self.known.as_ref().map(|known| &known.shapes[usize::from(deck == Deck::New)]);
        let mut is_moved = false;
        ui.allocate_ui_with_layout(size, row, |ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let label = "First beat";
            let font = FontId::proportional(12.5);
            let width = ui.painter().layout_no_wrap(label.to_owned(), font, l.text).size().x + 24.0;
            let resp = ui.add_enabled_ui(shape.is_some_and(|shape| shape.grid.is_some()), |ui| ui::pill(ui, label, false, width)).inner;
            ui::focus_ring(ui, &resp, l.pill(resp.rect.height()));
            is_moved = resp.on_hover_text(FIRST_BEAT).clicked();

            let tempo = shape.and_then(|shape| shape.grid).map(|grid| 60.0 / grid.beat).or(track.bpm.map(f64::from));
            let key = key_of(track.key.as_deref(), track.key_scale.as_deref()).map(camelot);
            for text in [key, tempo.map(|tempo| format!("{tempo:.0} BPM"))].into_iter().flatten() {
                ui.add(egui::Label::new(ui::strong(RichText::new(text).size(13.0).color(l.text))).extend());
            }
            if let Some(draft) = self.draft.filter(|_| size.x > 620.0 && self.left_alone().is_none()) {
                let place = match deck {
                    Deck::Old => format!("until {}", format_duration(draft.anchor(Deck::Old))),
                    Deck::New => format!("from {}", format_duration(draft.mix.enter)),
                };
                ui.add(egui::Label::new(RichText::new(place).size(13.0).color(l.text_dim)).extend());
            }

            let rest = ui.available_rect_before_wrap();
            let painter = ui.painter();
            let mark = Rect::from_center_size(pos2(rest.left() + 5.0, rest.center().y), Vec2::splat(10.0));
            painter.rect_filled(mark, l.round(3.0), ink);
            let mut x = mark.right() + 10.0;
            let title = line(painter, &track.title, FontId::new(16.0, ui::strong_family()), l.text, rest.right() - x);
            let artist = line(painter, &track.artist_name(), FontId::proportional(13.0), l.text_dim, rest.right() - x - title.size().x - 10.0);
            let shows_artist = artist.size().x > 36.0 || !artist.elided;
            let place = |x: f32, galley: &Galley| pos2(x, rest.center().y - galley.size().y / 2.0);
            painter.galley(place(x, &title), title.clone(), l.text);
            x += title.size().x + 10.0;
            if shows_artist {
                painter.galley(place(x, &artist), artist, l.text_dim);
            }
        });
        is_moved
    }

    fn waves(&mut self, ui: &mut Ui, envelopes: &mut Store, height: f32, inks: [Color32; 2]) {
        let l = look();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 2.0 * height + SEAM), Sense::hover());
        let lanes = [rect.with_max_y(rect.top() + height), rect.with_min_y(rect.bottom() - height)];
        let alone = self.left_alone();
        let grip = if alone.is_some() { 0.0 } else { GRIP };
        // each where its song is alone
        let ends = [lanes[0].with_max_x(rect.left() + grip), lanes[1].with_min_x(rect.right() - grip)];
        let half_seam = vec2(0.0, SEAM / 2.0);
        let mut lit = [false; 2];
        for ((deck, lane), lit) in DECKS.into_iter().zip(lanes).zip(&mut lit) {
            let can_move = self.draft.is_some() && alone.is_none();
            let resp = ui.interact(lane, self.wave_id(deck), if can_move { Sense::drag() } else { Sense::hover() });
            if can_move {
                self.move_song(ui, deck, &resp);
                *lit = resp.has_focus() || resp.hovered() || resp.dragged();
            }
        }
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let corners = l.round(8.0);
        painter.rect_filled(rect, corners, band());
        let (Some(known), Some(draft)) = (&self.known, self.draft) else {
            let say = |at: Pos2, text: &str| painter.text(at, Align2::CENTER_CENTER, text, FontId::proportional(14.0), l.text_dim);
            if self.troubles == [None; 2] {
                say(rect.center(), WAITING);
            }
            for (lane, trouble) in lanes.iter().zip(self.troubles) {
                trouble.map(|trouble| say(lane.center(), trouble));
            }
            return;
        };

        let mix = alone.map_or(draft.mix, |alone| alone.heard);
        let goal = View::of(&mix, known.beat(), rect.width());
        let is_free = self.drag.as_ref().is_some_and(|drag| matches!(drag.grab, Grab::Song { .. })) && ui.input(|input| input.modifiers.alt);
        let share = share_of_way(if is_free { FOLLOW } else { GLIDE }, ui::glide_time(ui.ctx()));
        let view = self.shown.get_or_insert(goal);
        if view.step(&goal, share) {
            ui::repaint_in(ui.ctx(), Duration::ZERO);
        }
        let view = *view;

        let pixel = 1.0 / ui.pixels_per_point();
        let at = |heard: f64| rect.left() + view.x_of(heard) as f32;
        let overlap = Rangef::new(at(0.0), at(view.length));
        painter.rect_filled(Rect::from_x_y_ranges(overlap, rect.y_range()), 0.0, l.accent.gamma_multiply(0.13));
        let volumes = [mix.old.volume, mix.new.volume];
        for (i, (deck, id)) in DECKS.into_iter().zip([self.old.id, self.new.id]).enumerate() {
            let wave = Wave { deck, view: &view, shape: &known.shapes[i], volume: volumes[i], envelope: envelopes.get(id) };
            wave.paint(&painter, lanes[i], ends[i], inks[i], lit[i], pixel);
        }
        let mut edges = Mesh::default();
        for x in [overlap.min, overlap.max] {
            strip(&mut edges, Rangef::new(x - 1.0, x + 1.0), rect.y_range(), l.accent, pixel);
        }
        if let Some(heard) = self.heard_now().filter(|heard| heard.is_finite()) {
            let x = at(heard);
            strip(&mut edges, Rangef::new(x - 1.5, x + 1.5), rect.y_range(), l.text, pixel);
        }
        if self.heard.is_some() {
            ui::repaint_in(ui.ctx(), Duration::ZERO);
        }
        painter.add(edges);
        if alone.is_some() {
            return;
        }
        for ((end, is_lit), seam) in ends.into_iter().zip(lit).zip([half_seam, -half_seam]) {
            let (fill, ink) = if is_lit { (l.accent, l.on_accent) } else { (color::lerp_color(l.panel_solid, l.accent, 0.34), l.text) };
            painter.rect_filled(end.union(end.translate(seam)), 0.0, l.panel_solid);
            let grip = Rect::from_center_size(end.center(), vec2(30.0, 20.0));
            painter.rect_filled(grip, l.pill(20.0), fill);
            ui::paint_icon(&painter, grip.center(), icons::ARROWS_HORIZONTAL, 16.0, l.ink(ink, fill), egui::FontFamily::Proportional);
        }
        for (deck, lane) in DECKS.into_iter().zip(lanes) {
            if self.is_by_keys && ui.memory(|memory| memory.has_focus(self.wave_id(deck))) {
                painter.rect_stroke(lane, corners, Stroke::new(2.0_f32, l.accent), StrokeKind::Inside);
            }
        }
    }

    fn move_song(&mut self, ui: &Ui, deck: Deck, resp: &Response) {
        let Some(draft) = self.draft else { return };
        if resp.drag_started_by(PointerButton::Primary) {
            resp.request_focus();
            self.is_by_keys = false;
            if let (Some(pressed), Some(view)) = (ui.input(|input| input.pointer.press_origin()), self.shown) {
                self.drag = Some(Drag { before: draft, pressed, has_moved: false, grab: Grab::Song { deck, view } });
            }
        }
        if resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        if let Some(pos) = resp.interact_pointer_pos().filter(|pos| (resp.dragged() || resp.drag_stopped()) && self.follows(*pos)) {
            if let Some(Drag { before, pressed, grab: Grab::Song { deck: grabbed, view }, .. }) = &self.drag {
                let moved = f64::from(pos.x - pressed.x);
                if *grabbed == deck {
                    let anchor = before.anchor(deck);
                    // the second that was grabbed stays under the pointer
                    let second = match deck {
                        Deck::Old => anchor - moved / view.scale,
                        Deck::New => {
                            let from = view.heard_at(f64::from(pressed.x - resp.rect.left()));
                            anchor + view.tempo.passed(from) - view.tempo.passed(from + moved / view.scale)
                        }
                    };
                    let (mut draft, is_free) = (*before, ui.input(|input| input.modifiers.alt));
                    if let Some(known) = &self.known {
                        draft.slide(&known.pair(), deck, second, is_free);
                    }
                    self.draft = Some(draft);
                }
            }
        }
        if resp.has_focus() && self.drag.is_none() {
            let filter = EventFilter { horizontal_arrows: true, ..EventFilter::default() };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(resp.id, filter));
            for (key, way) in [(Key::ArrowLeft, -1), (Key::ArrowRight, 1)] {
                for (modifiers, beats) in [(Modifiers::SHIFT, 4), (Modifiers::NONE, 1)] {
                    let count = ui.input_mut(|input| input.count_and_consume_key(modifiers, key));
                    for _ in 0..count {
                        self.change(|draft, pair| draft.step(pair, deck, way * beats));
                    }
                }
            }
        }
    }

    /// The kinds, the lengths and a line about the one that is chosen or pointed at.
    fn choices(&mut self, ui: &mut Ui) {
        let l = look();
        let state = self.known.as_ref().zip(self.draft);
        let refused = KINDS.map(|(_, kind)| state.as_ref().zip(kind).and_then(|((known, draft), kind)| draft.may(&known.pair(), kind).err()));
        let is_cut = self.draft.is_some_and(|draft| draft.mix.length <= 0.0);
        let alone = self.left_alone();
        let has_length = !is_cut && alone.is_none();
        let has_room = LENGTHS.map(|bars| has_length && state.as_ref().is_some_and(|(known, draft)| draft.may_last(&known.pair(), bars)));
        let draft = self.draft;
        let kind = draft.and_then(|draft| if draft.is_auto { Some(0) } else { KINDS.iter().position(|(_, kind)| *kind == Some(draft.mix.kind)) });
        // a crossfade that was changed by hand is a Fade without its beats
        let kind = kind.or(draft.map(|_| 1));
        let bars = draft.and_then(|draft| LENGTHS.iter().position(|bars| *bars == draft.bars)).filter(|_| has_length);
        let (labels, lengths) = (KINDS.map(|(label, _)| label), ["2", "4", "8", "16"]);

        let caption = |ui: &mut Ui, text: &str| ui.add(egui::Label::new(RichText::new(text).size(14.0).color(l.text_dim)).extend());
        // the greyed ones tell why
        let off_sense = if draft.is_some() { Sense::click() } else { Sense::hover() };
        let id = self.id();
        let mut kinds = Vec::new();
        let mut rooms = Vec::new();
        let beside = ui::segmented_size(ui, &labels).x + ui::segmented_size(ui, &lengths).x + 150.0;
        let mut length = |ui: &mut Ui| {
            caption(ui, "Length");
            rooms = ui::segments(ui, id.with("length"), &lengths, bars, |i| !has_room[i], off_sense);
            caption(ui, "bars");
        };
        let mut choose = |ui: &mut Ui| kinds = ui::segments(ui, id.with("kind"), &labels, kind, |i| draft.is_none() || refused[i].is_some(), off_sense);
        ui.spacing_mut().item_spacing = vec2(12.0, 10.0);
        if ui.available_width() >= beside {
            ui.horizontal(|ui| {
                choose(ui);
                let rest = ui::segmented_size(ui, &lengths).x + 2.0 * 12.0 + ["Length", "bars"].map(|text| ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(14.0), l.text).size().x).iter().sum::<f32>();
                ui.add_space((ui.available_width() - rest).max(0.0));
                length(ui);
            });
        } else {
            choose(ui);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 38.0), Layout::left_to_right(Align::Center), |ui| length(ui));
        }

        if ui.input(|input| input.pointer.any_pressed()) {
            self.asked_about = None;
        }
        let mut chosen_of = |is_length: bool, segments: &[Response], is_off: &dyn Fn(usize) -> bool| {
            let clicked = segments.iter().position(Response::clicked)?;
            if is_off(clicked) {
                self.asked_about = Some((is_length, clicked));
            }
            (!is_off(clicked)).then_some(clicked)
        };
        let chosen = chosen_of(false, &kinds, &|i| refused[i].is_some());
        let chosen_length = chosen_of(true, &rooms, &|i| !has_room[i]);
        if let Some(chosen) = chosen {
            if let Some(kind) = KINDS[chosen].1 {
                self.picked = None;
                self.change(|draft, pair| _ = draft.choose(pair, kind));
            } else {
                self.go_automatic();
            }
        }
        if let Some(chosen) = chosen_length {
            self.change(|draft, pair| _ = draft.last(pair, LENGTHS[chosen]));
        }

        let Some(draft) = self.draft else { return };
        let why_alone = self.known.as_ref().and_then(|known| known.alone).map(|alone| alone.why);
        let auto = || why_alone.map_or_else(|| of_auto(&draft), str::to_owned);
        let find = |is_it: fn(&Response) -> bool| {
            let kind = kinds.iter().position(is_it).map(|at| (false, at));
            kind.or_else(|| Some((true, rooms.iter().position(is_it)?)))
        };
        let subject = find(Response::contains_pointer).or(self.asked_about).or_else(|| find(Response::has_focus));
        let text = match subject {
            Some((false, at)) => match (refused[at], KINDS[at].1) {
                (Some(refused), _) => why_not(refused, labels[at]),
                (None, Some(kind)) => about(kind).to_owned(),
                (None, None) => auto(),
            },
            Some((true, _)) if alone.is_some() => CHOOSE_FIRST.to_owned(),
            Some((true, at)) if !has_room[at] => if is_cut { NO_LENGTH.to_owned() } else { why_not(Refused::NoRoom, "") },
            _ if draft.is_auto => auto(),
            _ if draft.has_own_curves => format!("{} with curves of your own.", labels[kind.unwrap_or(1)]),
            _ => about(draft.mix.kind).to_owned(),
        };
        // so high that nothing below moves when the text changes
        let font = FontId::proportional(12.5);
        let width = ui.available_width();
        let longest = format!("Oxytide chose Rise. {}", about(Kind::Rise));
        let height = ui.painter().layout(longest, font.clone(), l.text_dim, width).size().y;
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let galley = ui.painter().layout(text, font, l.text_dim, width);
        ui.painter().galley(rect.min, galley, l.text_dim);
    }

    fn panes(&mut self, ui: &mut Ui, height: f32, inks: [Color32; 2]) {
        const GAP: f32 = 16.0;
        let l = look();
        let nothing = self.why_no_curves();
        let is_on = self.draft.is_some() && nothing.is_none();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0 + height), Sense::hover());
        let width = (rect.width() - 2.0 * GAP) / 3.0;
        let mut pointed = None;
        for (i, (lane, label)) in LANES.into_iter().enumerate() {
            let left = rect.left() + i as f32 * (width + GAP);
            let area = Rect::from_min_max(pos2(left, rect.top() + 24.0), pos2(left + width, rect.bottom()));
            let is_dim = if is_on { 1.0 } else { 0.5 };
            let title = line(ui.painter(), label, FontId::proportional(14.0), l.text.gamma_multiply(is_dim), width);
            let beside = area.right() - left - title.size().x - 10.0;
            ui.painter().galley(pos2(left, rect.top()), title, l.text);
            if nothing.is_none() {
                ui.painter().rect_filled(area, l.round(8.0), band().gamma_multiply(is_dim));
            }
            let sense = if is_on { Sense::CLICK | Sense::DRAG } else { Sense::hover() };
            let resp = ui.interact(area, self.pane_id(lane), sense);
            if !is_on {
                continue;
            }
            if let Some(value) = self.pane(ui, lane, area, &resp, inks, &mut pointed) {
                let value = line(ui.painter(), &value, FontId::proportional(12.5), l.text_dim, beside);
                ui.painter().galley(pos2(area.right() - value.size().x, rect.top() + 1.0), value, l.text_dim);
            }
        }
        let has_keys = ui.memory(|memory| memory.allows_interaction(ui.layer_id()));
        if let Some((deck, lane, index)) = pointed.or(self.picked).filter(|_| is_on && has_keys && self.drag.is_none()) {
            if ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Delete)) {
                self.picked = None;
                self.change(|draft, _| _ = draft.remove_point(deck, lane, index));
                ui::repaint_in(ui.ctx(), Duration::ZERO);
            }
        }
        if let Some(why) = nothing {
            let area = rect.with_min_y(rect.top() + 24.0);
            let text = ui.painter().layout(why.to_owned(), FontId::proportional(14.0), l.text_dim, area.width());
            ui.painter().rect_filled(area, l.round(8.0), band().gamma_multiply(0.5));
            ui.painter().galley(area.center() - text.size() / 2.0, text, l.text_dim);
        }
    }

    /// One pane. What there is to say about what is held or pointed at.
    fn pane(&mut self, ui: &Ui, lane: Lane, area: Rect, resp: &Response, inks: [Color32; 2], pointed: &mut Option<(Deck, Lane, usize)>) -> Option<String> {
        let draft = self.draft?;
        let pointer = if resp.contains_pointer() { resp.hover_pos() } else { None };
        let nearest = |pos: Pos2| {
            // of two at one place the new song's is on top
            let points = [Deck::New, Deck::Old].into_iter().flat_map(|deck| {
                let curve = draft.curve(deck, lane);
                (0..curve.points().len()).map(move |i| (deck, i, place_in(area, lane, curve.points()[i])))
            });
            let near = points.map(|(deck, i, at)| (deck, i, at, at.distance(pos))).filter(|(.., apart)| *apart <= NEAR);
            near.min_by(|a, b| a.3.total_cmp(&b.3)).map(|(deck, i, at, _)| (deck, i, at))
        };

        if resp.drag_started_by(PointerButton::Primary) && !self.is_spent {
            if let Some((origin, (deck, index, at))) = ui.input(|input| input.pointer.press_origin()).and_then(|origin| Some((origin, nearest(origin)?))) {
                self.picked = Some((deck, lane, index));
                self.drag = Some(Drag { before: draft, pressed: origin, has_moved: false, grab: Grab::Point { deck, lane, index, beside: at - origin } });
            }
        }
        let mut held = None;
        if let Some(Drag { grab: Grab::Point { deck, lane: of, index, beside }, .. }) = self.drag {
            if let Some(pos) = resp.interact_pointer_pos().filter(|_| of == lane) {
                let point = point_at(area, lane, pos + beside);
                let follows = self.follows(pos);
                if let Some(draft) = self.draft.as_mut().filter(|_| follows) {
                    draft.set_point(deck, lane, index, point);
                }
                held = Some((deck, index));
            }
        }
        let hovered = pointer.filter(|_| self.drag.is_none()).and_then(nearest);
        if let Some(pos) = pointer.filter(|_| self.drag.is_none()) {
            // egui counts a click shortly before into a triple one
            let is_double = resp.double_clicked_by(PointerButton::Primary) || resp.triple_clicked_by(PointerButton::Primary);
            if is_double && hovered.is_none() {
                let point = point_at(area, lane, pos);
                if let Some(deck) = line_at(&draft, area, lane, pos) {
                    self.change(|draft, _| _ = draft.add_point(deck, lane, point));
                }
            }
            // egui takes a long touch for one with the second button
            if let Some((deck, index, _)) = hovered.filter(|_| resp.secondary_clicked()) {
                self.is_spent = resp.long_touched();
                self.picked = None;
                self.change(|draft, _| _ = draft.remove_point(deck, lane, index));
            }
            if resp.clicked() {
                self.picked = hovered.map(|(deck, index, _)| (deck, lane, index));
            }
        }
        if let Some((deck, index, _)) = hovered {
            *pointed = Some((deck, lane, index));
        }
        if held.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if hovered.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }

        let (draft, l) = (self.draft?, look());
        let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
        if lane != Lane::Bass {
            let as_recorded = place_in(area, lane, (0.0, if lane == Lane::Volume { 1.0 } else { 0.0 })).y;
            painter.hline(area.x_range(), as_recorded, Stroke::new(1.0_f32, l.text.gamma_multiply(0.14)));
        }
        let shown = held.or(hovered.map(|(deck, index, _)| (deck, index)));
        for (deck, ink, width) in [(Deck::Old, inks[0], 3.5_f32), (Deck::New, inks[1], 2.0)] {
            let curve = draft.curve(deck, lane);
            painter.add(egui::Shape::line(line_of(area, lane, &curve), Stroke::new(width, ink)));
            for (i, &point) in curve.points().iter().enumerate() {
                let at = place_in(area, lane, point);
                let is_shown = shown == Some((deck, i));
                let radius = if is_shown { 6.0 } else if resp.contains_pointer() { 4.5 } else { 3.5 };
                painter.circle(at, radius, ink, Stroke::new(1.5_f32, l.panel_solid.blend(band())));
            }
        }
        if let Some((deck, index)) = shown {
            return draft.curve(deck, lane).points().get(index).map(|point| told(lane, point.1));
        }
        let is_full = |deck: Deck| draft.curve(deck, lane).points().len() == Curve::MOST;
        pointer.and_then(|pos| line_at(&draft, area, lane, pos)).filter(|deck| is_full(*deck)).map(|_| FULL_LINE.to_owned())
    }

    fn buttons(&mut self, ui: &mut Ui) -> Option<EditorAsk> {
        let mut ask = None;
        let mut button = |ui: &mut Ui, is_on: bool, icon: &str, label: &str, is_primary: bool, answer: EditorAsk| {
            let resp = ui.add_enabled_ui(is_on, |ui| ui::action_button(ui, icon, label, is_primary)).inner;
            let l = look();
            if resp.has_focus() {
                ui.painter().rect_stroke(resp.rect.expand(2.0), l.pill(resp.rect.height()), Stroke::new(2.0_f32, l.text), StrokeKind::Inside);
            }
            if is_on && resp.clicked() {
                ask = Some(answer);
            }
            resp
        };
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 36.0), Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let (icon, label) = if self.heard.is_some() { (icons::STOP, "Stop") } else { (icons::PLAY, "Listen") };
            let why_off = self.left_alone().map(|alone| alone.why).or(self.silence);
            let resp = button(ui, self.heard.is_some() || self.draft.is_some() && why_off.is_none(), icon, label, true, self.listen());
            if let Some(why) = why_off {
                resp.on_disabled_hover_text(why);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                button(ui, true, "", "Done", false, EditorAsk::Closed);
                button(ui, self.draft.is_some_and(|draft| !draft.is_auto), "", "Back to automatic", false, EditorAsk::Automatic);
                // the lanes may say it already
                if let Some(why) = self.silence.filter(|why| ui.available_width() > 100.0 && !self.troubles.contains(&Some(*why))) {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(why).size(13.0).color(look().text_dim)).truncate());
                    });
                }
            });
        });
        ask
    }

    fn content(&mut self, ui: &mut Ui, envelopes: &mut Store, wave: f32) -> Option<EditorAsk> {
        let height = ui.ctx().screen_rect().height();
        let is_low = height < LOW;
        let inks = inks();
        ui.spacing_mut().item_spacing.y = 8.0;
        let mut first_beat = None;
        if self.song_line(ui, Deck::Old, inks[0]) {
            first_beat = Some(EditorAsk::FirstBeat(Deck::Old));
        }
        self.waves(ui, envelopes, wave, inks);
        if self.song_line(ui, Deck::New, inks[1]) {
            first_beat = Some(EditorAsk::FirstBeat(Deck::New));
        }
        // hints that do not apply keep their room, or the window would jump
        let hint = |ui: &mut Ui, applies: bool, text: &str| {
            let place = egui::UiBuilder::new();
            ui.scope_builder(if applies { place } else { place.invisible() }, |ui| note(ui, text));
        };
        hint(ui, self.left_alone().is_none(), HOW_TO_MOVE);
        ui.add_space(if is_low { 4.0 } else { 12.0 });
        ui.scope(|ui| self.choices(ui));
        ui.add_space(if is_low { 4.0 } else { 12.0 });
        if is_low {
            let icon = if self.shows_curves { icons::CARET_DOWN } else { icons::CARET_RIGHT };
            let resp = ui::toggle_button(ui, icon, "Curves", self.shows_curves);
            ui::focus_ring(ui, &resp, look().pill(resp.rect.height()));
            self.shows_curves ^= resp.clicked();
        }
        if !is_low || self.shows_curves {
            self.panes(ui, if height < 600.0 { 72.0 } else { 104.0 }, inks);
            let how = if ui.input(|input| input.has_touch_screen()) { HOW_TO_TOUCH } else { HOW_TO_SHAPE };
            hint(ui, self.why_no_curves().is_none(), how);
            ui.add_space(8.0);
        }
        note(ui, NOTE);
        first_beat
    }
}

/// Whose line the pointer is on. Of two at one place the new song's is on top.
fn line_at(draft: &Draft, area: Rect, lane: Lane, pos: Pos2) -> Option<Deck> {
    let (place, _) = point_at(area, lane, pos);
    let apart = |deck: &Deck| (place_in(area, lane, (place, draft.curve(*deck, lane).at(place))).y - pos.y).abs();
    [Deck::New, Deck::Old].into_iter().filter(|deck| apart(deck) <= NEAR).min_by(|a, b| apart(a).total_cmp(&apart(b)))
}

/// The curve through its points, and flat before the first and after the last one.
fn line_of(area: Rect, lane: Lane, curve: &Curve) -> Vec<Pos2> {
    let points = curve.points();
    let mut line: Vec<Pos2> = Vec::with_capacity(2 * points.len() + 2);
    line.push(place_in(area, lane, (0.0, curve.at(0.0))));
    for (i, &(place, value)) in points.iter().enumerate() {
        if let Some((from, before)) = i.checked_sub(1).map(|i| points[i]) {
            // the scale of the volume bends there
            if lane == Lane::Volume && (before - 1.0) * (value - 1.0) < 0.0 {
                line.push(place_in(area, lane, (from + (place - from) * (1.0 - before) / (value - before), 1.0)));
            }
        }
        line.push(place_in(area, lane, (place, value)));
    }
    line.push(place_in(area, lane, (1.0, curve.at(1.0))));
    line
}

struct Wave<'a> {
    deck: Deck,
    view: &'a View,
    shape: &'a Shape,
    volume: Curve,
    envelope: Option<&'a Envelope>,
}

impl Wave<'_> {
    /// How much is heard, 0 to 1. What is left out is not.
    fn volume_at(&self, heard: f64) -> f32 {
        let is_in = if self.deck == Deck::Old { heard < self.view.length } else { heard >= 0.0 };
        let is_alone = if self.deck == Deck::Old { heard < 0.0 } else { heard >= self.view.length };
        if is_alone { 1.0 } else if is_in { self.volume.at((heard / self.view.length) as f32).min(1.0) } else { 0.0 }
    }

    fn paint(&self, painter: &Painter, lane: Rect, end: Rect, ink: Color32, is_lit: bool, pixel: f32) {
        let l = look();
        let Self { deck, view, shape, .. } = *self;
        let x = |second: f64| lane.left() + view.x(deck, second) as f32;
        let [from, to] = [0.0, view.width].map(|x| view.second(deck, x).clamp(0.0, shape.seconds));
        let mut mesh = Mesh::default();
        if is_lit {
            strip(&mut mesh, Rangef::new(x(from), x(to)), lane.y_range(), l.text.gamma_multiply(0.06), pixel);
        }

        if let Some(Grid { beat, first, .. }) = shape.grid {
            // they meet in the middle of the seam
            let y = if deck == Deck::Old { Rangef::new(lane.top(), lane.bottom() + SEAM / 2.0) } else { Rangef::new(lane.top() - SEAM / 2.0, lane.bottom()) };
            for count in ((from - first) / beat).ceil() as i64..=((to - first) / beat).floor() as i64 {
                let (alpha, half) = if count.rem_euclid(4) == 0 { (0.42, 0.75) } else { (0.15, 0.5) };
                let x = x(first + count as f64 * beat);
                strip(&mut mesh, Rangef::new(x - half, x + half), y, l.text.gamma_multiply(alpha), pixel);
            }
        }

        let step = shape.grid.map_or(BAR / view.scale, |grid| grid.beat / (grid.beat * view.scale / BAR).round().max(1.0));
        let first = shape.grid.map_or(0.0, |grid| grid.first.rem_euclid(step));
        let half = lane.height() / 2.0;
        for bar in ((from - first) / step).floor() as i64..=((to - first) / step).ceil() as i64 {
            let begin = first + bar as f64 * step;
            let share = self.envelope.and_then(|envelope| Some((envelope.level(begin.max(0.0), begin + step)? / envelope.reference()).min(1.0)));
            if begin < -step / 2.0 || begin >= shape.seconds {
                continue;
            }
            // the root lifts quiet parts, which most transitions lie in
            let height = (share.unwrap_or(0.0).powf(0.7) * 0.9 * half).max(0.75);
            let alpha = lerp(0.26..=1.0, self.volume_at(view.heard(deck, begin + step / 2.0)));
            let span = Rangef::new(x(begin), x(begin + step) - 1.2);
            // none is cut in half by the end with the grip
            let apart = (span.min - end.right()).max(end.left() - span.max);
            let alpha = alpha * (apart / span.span().max(1.0)).clamp(0.0, 1.0);
            strip(&mut mesh, span, Rangef::new(lane.center().y - height, lane.center().y + height), ink.gamma_multiply(alpha), pixel);
        }
        painter.add(mesh);
    }
}

impl App {
    /// `uuid`: of the list in which `new` follows on `old`.
    pub(super) fn open_mix_editor(&mut self, uuid: &str, old: &Track, new: &Track) {
        self.close_mix_editor();
        self.tell_if_not_kept();
        self.ask_for_lyrics_of([old.id, new.id].into_iter());
        let list = self.list_key(uuid);
        self.mix_editor = Some(MixEditor {
            kept: self.mixing.mixes().get(&list, old.id, new.id).cloned(),
            list,
            old: old.clone(),
            new: new.clone(),
            known: None,
            draft: None,
            silence: None,
            troubles: [None; 2],
            undo: Vec::new(),
            drag: None,
            shown: None,
            shows_curves: false,
            rest: None,
            is_by_keys: false,
            is_spent: false,
            asked_about: None,
            picked: None,
            heard: None,
            ask: None,
            #[cfg(test)]
            asked: Vec::new(),
        });
    }

    fn shape_to_edit(&self, song: &Track) -> Option<Shape> {
        #[cfg(debug_assertions)]
        if crate::demo::is_silent() {
            return crate::demo::shape(song.id, f64::from(song.duration)).map(|shape| self.mixing.corrected(song.id, shape));
        }
        self.mixing.shape(song.id)
    }

    pub(super) fn learn_pair(&mut self, editor: &mut MixEditor) {
        #[cfg(debug_assertions)]
        if crate::demo::is_silent() {
            for song in [&editor.old, &editor.new] {
                if let Some(envelope) = Some(song).filter(|song| !self.envelopes.has_whole(song.id)).and_then(|song| crate::demo::envelope(song.id, song.duration.into())) {
                    self.envelopes.set_whole(song.id, envelope);
                }
            }
        }
        let news = (self.mixing.news(), self.lyrics_rev);
        let songs = [&editor.old, &editor.new];
        editor.silence = self.why_silent(songs);
        editor.troubles = songs.map(|song| self.why_unknown(song));
        let [Some(old), Some(new)] = songs.map(|song| self.shape_to_edit(song)) else { return };
        // lyrics can move an automatic draft, which would end a preview for no reason that is seen
        let can_wait = self.listening.is_some();
        if editor.drag.is_some() || editor.known.as_ref().is_some_and(|known| (known.news == news || can_wait) && known.shapes == [old, new]) {
            return;
        }
        let keys = songs.map(|song| key_of(song.key.as_deref(), song.key_scale.as_deref()));
        let sung = songs.map(|song| self.sung(song));
        let shapes = [old, new];
        let alone = self.left_alone(songs[0], songs[1], &shapes);
        if !editor.learn(Known { shapes, keys, sung, fallback: self.cfg.crossfade_secs, alone, news }) {
            self.toast(OTHER_LENGTH.into());
        }
    }

    /// Instead of the keys for the player.
    pub(super) fn mix_editor_keys(&mut self, ctx: &egui::Context) {
        let Some(editor) = &mut self.mix_editor else { return };
        if ctx.input(|input| [Key::Tab, Key::ArrowLeft, Key::ArrowRight].iter().any(|key| input.key_pressed(*key))) {
            (editor.is_by_keys, editor.asked_about) = (true, None);
        }
        let pressed = |modifiers, key| ctx.input_mut(|input| input.consume_key(modifiers, key));
        if editor.drag.is_some() && pressed(Modifiers::NONE, Key::Escape) {
            editor.draft = editor.drag.take().map(|drag| drag.before);
        }
        // also where it would press the button that has the focus
        if pressed(Modifiers::NONE, Key::Space) && editor.draft.is_some() {
            editor.ask = Some(editor.listen());
        }
        // it means "redo" to many
        pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
        if pressed(Modifiers::COMMAND, Key::Z) && editor.drag.is_none() {
            if let Some(before) = editor.undo.pop() {
                // since then another shape can have come
                let now = editor.known.as_ref().filter(|_| before.is_auto).map(|known| Draft::automatic(&known.pair()));
                (editor.draft, editor.picked) = (Some(now.unwrap_or(before)), None);
            }
        }
    }

    pub(super) fn mix_editor_modal(&mut self, ctx: &egui::Context) -> Option<EditorAsk> {
        let mut editor = self.mix_editor.take()?;
        self.learn_pair(&mut editor);
        let l = look();
        let screen = ctx.screen_rect().size();
        let most = (screen - Vec2::splat(2.0 * l.border)).max(Vec2::ZERO);
        let width = (screen.x - 120.0).clamp(560.0, 980.0).min(most.x);
        let is_small = screen.x < 760.0 || screen.y < LOW;
        let margin = if is_small { vec2(16.0, 14.0) } else { vec2(30.0, 24.0) };
        let frame = egui::Frame::new().fill(l.panel_solid).stroke(l.outline()).corner_radius(l.round(18.0)).inner_margin(egui::Margin::symmetric(margin.x as i8, margin.y as i8));
        // nothing of another pair goes on in it, neither the place it was scrolled to nor a highlight
        let modal = egui::Modal::new(editor.id()).frame(frame).show(ctx, |ui| {
            const BUTTONS: f32 = 36.0;
            let width = (width - 2.0 * margin.x).max(0.0);
            let above = if is_small { 12.0 } else { 18.0 };
            let room = (most.y - 2.0 * margin.y - BUTTONS - above).max(0.0);
            ui.set_width(width);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            // sideways too: the letters of a theme can be wide
            let area = egui::ScrollArea::both().id_salt("mix_editor_scroll").max_height(room).min_scrolled_height(0.0).auto_shrink([false, true]);
            let wave = wave_height(screen.y, room, editor.rest);
            let shown = area.show(ui, |ui| {
                ui.set_width(width);
                editor.content(ui, &mut self.envelopes, wave)
            });
            let rest = shown.content_size.y - 2.0 * wave - SEAM;
            if editor.rest.replace(rest).is_none_or(|before| (before - rest).abs() > 0.5) {
                ui::repaint_in(ctx, Duration::ZERO);
            }
            let ask = shown.inner;
            if shown.content_size.y > shown.inner_rect.height() + 1.0 {
                let line = shown.inner_rect.x_range().expand(margin.x);
                ui.painter().hline(line, shown.inner_rect.bottom(), Stroke::new(1.0_f32, l.text.gamma_multiply(0.25)));
            }
            ui.add_space(above);
            editor.buttons(ui).or(ask)
        });
        if !ctx.input(|input| input.pointer.primary_down()) {
            editor.end_drag();
            editor.is_spent = false;
        }
        let ask = editor.ask.take().or(modal.inner).or(modal.should_close().then_some(EditorAsk::Closed));
        self.mix_editor = Some(editor);
        ask
    }
}

#[cfg(test)]
mod tests;
