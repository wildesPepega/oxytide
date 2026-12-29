//! The timeline of the detail view: the waveforms and lyrics of the queue on one axis, and its three levels.

use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::emath::{lerp, GuiRounding as _};
use eframe::egui::epaint::TextShape;
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    self, pos2, vec2, Color32, Event, FontId, Galley, Id, Mesh, MouseWheelUnit, Painter, PointerButton, Pos2, Rangef, Rect, Sense,
    TextFormat, Vec2,
};

use super::ribbon::{self, Places};
use super::stage::{Goal, Grab, Scene};
use super::Want;
use crate::app::App;
use crate::envelope::Envelope;
use crate::lyrics::{active_line, ribbon_at, smoothstep};
use crate::model::format_duration;
use crate::theme::layout::{inside, Drawing, Placed, What};
use crate::theme::parts::{Element, GroupStyle, Options, Piece, PLAYHEAD};
use crate::theme::read::has;
use crate::theme::{file_look, look};
use crate::timeline::{bars, margins, same_entry, zooms, Axis, Level, Now, View, Wave, Wish};
use crate::ui;

/// How far above and below its area it draws.
pub const REACH: f32 = 24.0;
const LEVELS: [(&str, Level); 3] = [("Queue", Level::Queue), ("Song", Level::Song), ("Lyrics", Level::Lyrics)];
/// Of the window's height, on the lyrics level and on the queue level.
pub const HALF: RangeInclusive<f32> = 0.135..=0.105;
pub const BAND: Color32 = Color32::from_black_alpha(0x38);
/// How much of the page's ground lies between a text and a cover of the relief behind it. White on a white cover
/// is still readable.
const SHADE: f32 = 0.75;
/// Between two songs.
const GAP: f32 = 2.0;
/// The share of its ink that is left of a part that a transition leaves out.
const LEFT_OUT: f32 = 0.5;
/// Of the time at the playhead, and how far beside it.
pub const TIME: f32 = 15.0;
pub const BESIDE_PLAYHEAD: f32 = 9.0;
const TITLE: f32 = 14.0;
/// Between a title and the next one.
const TITLE_GAP: f32 = 10.0;
/// A title that is cut shorter than this is left out.
const LEAST_LETTERS: usize = 3;
/// egui lays out all letters of a text before it cuts it.
const LONGEST_TITLE: usize = 200;
/// How far around the playhead the bars jump with the kick drum.
const BUMP_REACH: f32 = 70.0;
/// The lyrics can be seen above the first nearness, and all of them from the second one on.
const LYRICS_SEEN: (f32, f32) = (0.55, 0.78);
/// Between the playhead and the sung line.
const BEFORE_LINE: f32 = 14.0;
/// egui counts a notch of a mouse wheel as less.
pub const NOTCH: f32 = 100.0;
/// The end of a song is no place to start it from.
const BEFORE_END: f64 = 0.5;

/// The most seconds between two frames while nothing moves but the song.
const FRAME_GAP: f32 = 0.25;

fn labels() -> [&'static str; 3] {
    LEVELS.map(|(label, _)| label)
}

pub fn levels_size(ui: &egui::Ui) -> Vec2 {
    ui::segmented_size(ui, &labels())
}

/// A filled rectangle with soft edges on the left and right, so that it can move by less than a pixel.
pub fn strip(mesh: &mut Mesh, x: Rangef, y: Rangef, color: Color32, pixel: f32) {
    let soft = pixel.min(x.span()) / 2.0;
    let color = color.gamma_multiply((x.span() / pixel).min(1.0));
    let first = mesh.vertices.len() as u32;
    let edges = [(x.min - soft, Color32::TRANSPARENT), (x.min + soft, color), (x.max - soft, color), (x.max + soft, Color32::TRANSPARENT)];
    for (x, color) in edges {
        mesh.colored_vertex(pos2(x, y.min), color);
        mesh.colored_vertex(pos2(x, y.max), color);
    }
    for corner in [0, 2, 4].map(|corner| first + corner) {
        mesh.add_triangle(corner, corner + 1, corner + 2);
        mesh.add_triangle(corner + 2, corner + 1, corner + 3);
    }
}

fn baseline(galley: &Galley) -> Option<f32> {
    Some(galley.rows.first()?.glyphs.first()?.pos.y)
}

/// One row of text that begins at `at` on its baseline, on whole pixels.
fn draw_text(painter: &Painter, galley: Arc<Galley>, at: Pos2, color: Color32) {
    let Some(baseline) = baseline(&galley) else { return };
    painter.add(TextShape::new(at - vec2(0.0, baseline), galley, color).with_override_text_color(color));
}

/// The same scaled from there, and between two pixels too: egui can do neither, so this takes a copy.
fn draw_scaled(painter: &Painter, galley: &Galley, at: Pos2, scale: Vec2, color: Color32) {
    let Some(baseline) = baseline(galley) else { return };
    let place = |pos: Pos2| at + vec2(pos.x, pos.y - baseline) * scale;
    let mut galley = galley.clone();
    for row in &mut galley.rows {
        for vertex in &mut row.visuals.mesh.vertices {
            vertex.pos = place(vertex.pos);
        }
        let bounds = row.visuals.mesh_bounds;
        row.visuals.mesh_bounds = Rect::from_min_max(place(bounds.min), place(bounds.max));
    }
    galley.mesh_bounds = Rect::from_min_max(place(galley.mesh_bounds.min), place(galley.mesh_bounds.max));
    painter.add(TextShape::new(Pos2::ZERO, Arc::new(galley), color).with_override_text_color(color));
}

pub fn lay_out(painter: &Painter, text: &str, font: FontId) -> Arc<Galley> {
    painter.layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
}

/// What the timeline is drawn in, on its band.
pub struct Inks {
    /// Of the current song and of the others.
    pub bars: [Color32; 2],
    pub sung: Color32,
    pub text: Color32,
    /// Between a cover and the text on it.
    pub shade: Color32,
}

impl Inks {
    pub fn new() -> Self {
        let l = look();
        let (under, shade) = (l.background.blend(BAND), l.background.gamma_multiply(SHADE));
        match file_look().duo {
            Some(duo) => Self { bars: [duo.light, duo.mid], sung: l.ink(duo.light, under), text: l.ink(Color32::WHITE, under), shade },
            None => Self { bars: [l.accent, l.text_dim], sung: l.accent, text: l.text, shade },
        }
    }
}

/// The sizes of the timeline in this frame.
struct Bounds {
    area: Rect,
    middle: f32,
    half: f32,
    pixel: f32,
    playhead: f32,
    far: f32,
    nearness: f32,
}

impl App {
    /// Finds the size of the lyrics on the timeline, before the font texture is filled.
    pub(super) fn measure_ribbon(&mut self, ui: &egui::Ui, drawing: &Drawing) {
        if self.current.is_none() || !has(drawing, &|piece| piece.element == Element::Timeline) {
            return;
        }
        self.load_track_info();
        self.need_lyrics();
        self.set_timed_lines();
        let window = ui.ctx().screen_rect().size();
        let area = if let Some(scene) = &self.stage.scene {
            scene.area.size()
        } else {
            let placed = self.arranged(ui, drawing);
            area_in(drawing, ui.max_rect(), ui.ctx().screen_rect(), &placed).map_or(window, |(_, area)| area.size())
        };
        let half = (window.y * HALF.start()).min(area.y / 2.0);
        self.stage.ribbon.measure(ui.ctx(), &mut self.large_text, &self.lyrics_view, half, area.x);
    }

    /// Before the relief and the timeline are drawn, in whatever order: moves everything on by one frame.
    pub(super) fn step_stage(&mut self, ui: &egui::Ui, drawing: &Drawing, placed: &[Placed]) {
        let ctx = ui.ctx();
        let timeline = area_in(drawing, ui.max_rect(), ctx.screen_rect(), placed);
        let has_relief = find(placed, Element::Relief).is_some();
        if !self.draws_detail() && self.stage.opening.keeps_detail() {
            // it can come back out of its copy as it was
            self.stage.pass = Some(ctx.cumulative_pass_nr());
            self.end_drag();
            return;
        }
        let last = self.stage.scene.take();
        if self.current.is_none() || timeline.is_none() && !has_relief {
            self.end_drag();
            return;
        }
        let pass = ctx.cumulative_pass_nr();
        self.stage.opens = self.stage.pass.replace(pass).is_none_or(|last| pass > last + 1);
        let Some((piece, area)) = timeline else {
            self.end_drag();
            return;
        };
        let last = last.filter(|_| !self.stage.opens);
        self.step_timeline(ctx, piece, area, has_relief, last);
        self.stage.moves |= self.stage.live > 0.0 && self.motion_amount() > 0.0;
        if !has_relief {
            let goal = Goal { is_live: self.playing && !self.finished, rises: true, mouse: Vec2::ZERO, amount: self.motion_amount(), far: 0.0 };
            self.stage.step_live(ui::glide_time(ctx), goal);
        }
        if self.stage.moves {
            ui::repaint_in(ctx, Duration::ZERO);
        }
    }

    fn step_timeline(&mut self, ctx: &egui::Context, piece: &Piece, area: Rect, has_relief: bool, last: Option<Scene>) {
        let playhead = if let Options::Timeline { playhead } = piece.options { playhead } else { PLAYHEAD };
        self.stage.ribbon.lay_out(&self.large_text);
        let clock = ctx.input(|input| input.time);
        if last.is_none() {
            self.stage.lyrics = (false, None);
        }
        let song = self.current.as_ref().map(|song| song.id);
        self.stage.note_lyrics(song.filter(|_| self.lyrics.is_none()), clock);
        let (has_lyrics, lyrics_zoom) = self.stage.lyrics;
        let axis = self.axis();
        let margins = margins(area.x_range(), ctx.screen_rect().x_range());
        let zooms = zooms(area.width(), margins, &axis, lyrics_zoom);
        let current = |axis: &Axis| axis.spans.get(axis.current).map(|span| (span.index, span.id));
        let opens_on = self.stage.opens_on.take();
        match &last {
            Some(last) => {
                // it was still closing
                if let Some(wish) = opens_on {
                    self.stage.view.wish(wish);
                }
                if current(&last.axis) != current(&axis) {
                    self.stage.view.follow_song(&last.axis, &axis);
                }
                if self.stage.grab.is_some() && last.axis != axis {
                    self.follow_queue(&last.axis, &axis);
                }
                self.follow_drag(ctx, last, &axis);
            }
            None => {
                self.end_drag();
                self.stage.removed_at = None;
                self.stage.view.open(opens_on.unwrap_or_default(), zooms);
            }
        }
        let dragged = self.stage.grab.as_ref().and_then(|grab| grab.place).or(self.scrubbing.then_some(self.scrub));
        let now = Now {
            time: dragged.unwrap_or_else(|| self.time_on(&axis)),
            clock,
            is_dragged: dragged.is_some(),
            has_lyrics,
            width: area.width(),
            margins,
            playhead,
            comes_from: self.stage.opening.playhead().map(|(front, share)| (front - area.left(), share)),
        };
        self.hold_row(ctx, &axis);
        self.stage.moves |= self.stage.view.step(ui::glide_time(ctx), &now, &axis, zooms) || self.stage.fade.is_under_way();
        if let Some(rest) = self.stage.view.row_rests(clock) {
            ui::repaint_in(ctx, Duration::from_secs_f64(rest));
        }
        self.stage.scene = Some(Scene { axis, now, zooms, area, has_relief });
    }

    /// Where the song is. One that is over is at its end, even if the last position is from a moment before.
    fn time_on(&mut self, axis: &Axis) -> f64 {
        let length = axis.spans.get(axis.current).map_or(0.0, |span| span.length);
        let position = self.heard_position().max(0.0).min(length);
        if self.finished && length - position < 1.0 { length } else { position }
    }

    /// Nothing is sought. Returns whether there was a drag.
    pub(in crate::app) fn end_drag(&mut self) -> bool {
        let was_moved = self.stage.press.take().is_some_and(|press| press.is_drag);
        let was_dragged = self.stage.grab.take().is_some_and(|grab| grab.place.is_some());
        if was_dragged {
            self.scrubbing = false;
        }
        was_dragged || was_moved
    }

    /// The queue has changed while the mouse button is down.
    fn follow_queue(&mut self, before: &Axis, after: &Axis) {
        let current = |axis: &Axis| axis.spans.get(axis.current).map(|span| span.index);
        let is_same_song = current(before).and_then(|index| same_entry(before, index, after)).is_some_and(|span| Some(span.index) == current(after));
        if !is_same_song {
            self.end_drag();
        } else if let Some(grab) = &mut self.stage.grab {
            grab.on = grab.on.and_then(|on| moved(on, before, after));
        }
    }

    fn follow_drag(&mut self, ctx: &egui::Context, last: &Scene, axis: &Axis) {
        let can_seek = self.can_seek();
        if !can_seek && self.stage.grab.as_ref().is_some_and(|grab| grab.place.is_some()) {
            self.end_drag();
        }
        let (slack, view) = (ctx.options(|options| options.input_options.max_click_dist), &self.stage.view);
        // a finger that was lifted has no latest position
        let (is_down, pointer) = ctx.input(|input| (input.pointer.primary_down(), input.pointer.interact_pos()));
        let Some(grab) = &mut self.stage.grab else { return };
        let pointer = pointer.unwrap_or(pos2(grab.pointer, grab.at.y));
        if grab.place.is_none() && (!can_seek || pointer.distance(grab.at) <= slack) {
            return;
        }
        let from = grab.place.unwrap_or_else(|| view.shown(&last.now));
        let zoom = f64::from(view.points_per_second());
        let to = if last.far(view) > 0.5 { last.time_at(view, pointer.x) } else { from - f64::from(pointer.x - grab.pointer) / zoom };
        let within = |axis: &Axis| to.max(axis.ends().0).min(axis.ends().1);
        let place = within(axis);
        self.stage.moves |= (place - from).abs() * zoom > 0.25;
        (grab.place, grab.pointer) = (Some(place), pointer.x);
        self.start_scrub();
        self.scrub = place.clamp(0.0, self.duration.max(0.0));
        if !is_down {
            // what lay there when it was let go
            let on = on_axis(&last.axis, within(&last.axis)).and_then(|on| moved(on, &last.axis, axis));
            self.wants.extend(on.map(|(index, id, at)| Want::From { index, id, at }));
        }
    }

    /// Plays that song of the queue from `at` seconds, if it still is there.
    pub(super) fn play_from(&mut self, index: usize, id: u64, at: f64) {
        let axis = self.axis();
        let is_heard = axis.spans.get(axis.current).is_some_and(|span| (span.index, span.id) == (index, id));
        let is_there = self.has_song(index, id);
        if self.in_jam() {
            if is_there {
                self.jam_play_from(index, at, is_heard);
            }
        } else if is_heard {
            self.seek(at);
        } else if is_there {
            self.queue_jump_to(index, at);
        }
    }

    /// How soon the playhead has moved on by a pixel.
    pub(in crate::app) fn timeline_gap(&self, ctx: &egui::Context) -> Option<Duration> {
        let scene = self.stage.scene.as_ref().filter(|_| self.runs())?;
        let shows_lyrics = scene.now.has_lyrics && self.stage.view.nearness(scene.zooms) > LYRICS_SEEN.0;
        let per_pixel = if shows_lyrics { 0.0 } else { 1.0 / (self.stage.view.points_per_second() * ctx.pixels_per_point()) };
        Some(Duration::from_secs_f32(per_pixel.min(FRAME_GAP)).max(self.pace(true, true)))
    }

    pub(super) fn piece_levels(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = &self.stage.scene else { return };
        let level = self.stage.view.level(scene.zooms);
        let selected = LEVELS.iter().position(|(_, other)| *other == level);
        let why = if self.lyrics.is_some() { "This song has no timed lyrics" } else { "The lyrics have not arrived" };
        let is_without = !scene.now.has_lyrics && !self.stage.awaits_lyrics(scene.now.clock);
        let without = is_without.then_some((2, why));
        if let Some(clicked) = ui::segmented_without(ui, ui.id().with("levels"), &labels(), selected, without) {
            self.stage.before_queue = None;
            self.stage.view.wish(Wish::Level(LEVELS[clicked].1));
            ui::repaint_in(ui.ctx(), Duration::ZERO);
        }
    }

    pub(super) fn piece_timeline(&mut self, ui: &mut egui::Ui) {
        let Some(scene) = self.stage.scene.take() else { return };
        self.take_mouse(ui, &scene);
        let (view, height) = (&self.stage.view, ui.ctx().screen_rect().height());
        let (far, pixel) = (scene.far(view), 1.0 / ui.pixels_per_point());
        let bounds = Bounds {
            area: scene.area,
            middle: scene.area.center().y.round_to_pixels(ui.pixels_per_point()),
            half: (height * lerp(HALF, far)).min(scene.area.height() / 2.0),
            pixel,
            playhead: scene.playhead(view),
            far,
            nearness: view.nearness(scene.zooms),
        };
        if bounds.half > 0.0 && scene.area.width() > 0.0 {
            let inks = Inks::new();
            let lyrics = smoothstep(LYRICS_SEEN.0, LYRICS_SEEN.1, bounds.nearness);
            if scene.has_relief && lyrics > 0.0 {
                let band = Rect::from_x_y_ranges(scene.area.x_range(), Rangef::new(bounds.middle - bounds.half, bounds.middle + bounds.half));
                ui.painter().rect_filled(band, 0.0, inks.shade.gamma_multiply(lyrics));
            }
            if lyrics > 0.0 && self.stage.ribbon.has_lyrics() {
                self.stage.fade.note_drawn();
            }
            self.draw_songs(ui.painter(), &scene, &bounds, &inks);
            self.draw_lyrics(ui.painter(), &scene, &bounds, &inks);
            self.draw_playhead(ui.painter(), &scene, &bounds, &inks);
        }
        let area = scene.area;
        self.stage.scene = Some(scene);
        self.queue_texts(ui, area);
    }

    fn take_mouse(&mut self, ui: &egui::Ui, scene: &Scene) {
        let song = self.current.as_ref().map(|song| song.id);
        // not `Sense::click_and_drag`: the keyboard has nothing to do here
        let resp = ui.interact(scene.area, Id::new(("timeline", song)), Sense::CLICK | Sense::DRAG);
        let (can_seek, current) = (self.can_seek(), scene.axis.spans.get(scene.axis.current).map(|span| span.index));
        let is_playable = |(index, ..): &(usize, u64, f64)| can_seek || Some(*index) != current;
        let song_at = |view: &View, at: Pos2| on_axis(&scene.axis, scene.time_at(view, at.x)).filter(is_playable);
        if can_seek || resp.hover_pos().is_some_and(|at| song_at(&self.stage.view, at).is_some()) {
            ui::pointer_on_hover(&resp);
        }
        // the pointer can be elsewhere by the end of the frame, and the button up again
        let pressed = ui.input(|input| input.events.iter().rev().find_map(pressed_at));
        if let Some(at) = pressed.filter(|_| resp.is_pointer_button_down_on() || resp.clicked()) {
            self.stage.grab = Some(Grab { at, on: song_at(&self.stage.view, at), place: None, pointer: at.x });
        }
        if resp.clicked() {
            // with another button down, egui takes the end of a drag for a click
            let on = self.stage.grab.take_if(|grab| grab.place.is_none()).and_then(|grab| grab.on);
            // the song may have ended since the press
            let on = on.filter(is_playable);
            self.wants.extend(on.map(|(index, id, at)| Want::From { index, id, at }));
        }
        self.turn_row(ui, &resp, scene);
        let is_covered = ui.ctx().pointer_latest_pos().is_some_and(|at| self.stage.opening.covers(at));
        if resp.contains_pointer() && !is_covered {
            let page = ui.ctx().screen_rect().height();
            let delta: f32 = ui.input_mut(|input| {
                input.smooth_scroll_delta = Vec2::ZERO;
                input.events.iter().map(|event| wheel(event, page)).sum()
            });
            if delta != 0.0 {
                self.stage.before_queue = None;
                self.stage.view.wheel(-delta, scene.zooms, scene.now.has_lyrics);
                ui::repaint_in(ui.ctx(), Duration::ZERO);
            }
        }
    }

    fn draw_songs(&mut self, painter: &Painter, scene: &Scene, bounds: &Bounds, inks: &Inks) {
        let Bounds { area, middle, half, pixel, playhead, far, nearness } = *bounds;
        let kick = self.stage.live * self.pulse.kick(0.0) * self.motion_amount() * 0.25;
        let behind_lyrics = lerp(1.0..=0.5, smoothstep(0.55, 0.8, nearness));
        let (ctx, mut glides) = (painter.ctx(), false);
        let (dt, pass) = (ui::glide_time(ctx), ctx.cumulative_pass_nr());
        // a frame of the slow pace counts whole here, a long rest does not
        let passed = ctx.input(|input| input.unstable_dt).min(0.2);
        // the preload can have moved on to another song since the engine was told
        let joint = self.mixing.joint(self.position).filter(|(song, _)| self.preload.is_some_and(|(.., id)| id == *song));
        for (place, span) in scene.axis.spans.iter().enumerate() {
            let reach = scene.reach(&self.stage.view, span);
            if reach.max < area.left() || reach.min > area.right() {
                continue;
            }
            #[cfg(debug_assertions)]
            if crate::demo::is_silent() && !self.envelopes.has_whole(span.id) {
                if let Some(envelope) = crate::demo::envelope(span.id, span.length) {
                    self.envelopes.set_whole(span.id, envelope);
                }
            }
            let is_current = place == scene.axis.current;
            let ink = inks.bars[usize::from(!is_current)].gamma_multiply(if is_current { behind_lyrics } else { 1.0 });
            let alpha = |is_played| if is_played { 0.9 } else { 0.38 };
            let view = &self.stage.view;
            let width = view.bar_width();
            let envelope = self.envelopes.get(span.id);
            let (wave, drawn_in) = self.stage.waves.entry(span.id).or_insert_with(|| (Wave::new(envelope), pass));
            // the queue can have a song twice
            if std::mem::replace(drawn_in, pass) != pass {
                glides |= wave.step(envelope, dt, passed);
            }
            let is_over = wave.is_settled() && envelope.is_some_and(Envelope::has_before);
            let bars = bars(span, envelope.map(|envelope| (envelope, *wave)), view, &scene.now, scene.zooms, -width, area.width(), is_current);
            // where this song is heard with a transition, and where the other one sounds with it
            let (heard, both) = joint
                .filter(|_| span.has_length)
                .and_then(|(next, mix)| {
                    let x = |seconds| area.left() + view.x_of(span.start + seconds, &scene.now, scene.zooms);
                    if is_current {
                        let end = x(mix.leave + mix.length);
                        Some((Rangef::new(f32::NEG_INFINITY, end), Rangef::new(x(mix.leave), end)))
                    } else if place == scene.axis.current + 1 && span.id == next {
                        let start = x(mix.enter);
                        Some((Rangef::new(start, f32::INFINITY), Rangef::new(start, x(mix.enter + mix.tempo.passed(mix.length)))))
                    } else {
                        None
                    }
                })
                .unwrap_or((Rangef::EVERYTHING, Rangef::NOTHING));
            let faded = |color: Color32, is_heard| if is_heard { color } else { color.gamma_multiply(LEFT_OUT) };
            let mut mesh = Mesh::default();
            // with the band and the line under an overlap
            let strips = if envelope.is_some() { bars.size_hint().0 + 2 } else { 4 };
            mesh.reserve_vertices(8 * strips);
            mesh.reserve_triangles(6 * strips);
            // as far as it can be seen: a song can be millions of points wide
            let band = Rangef::new(reach.min.max(area.left() - GAP), (reach.max - GAP).min(area.right() + GAP));
            if band.min < band.max {
                strip(&mut mesh, band, Rangef::new(middle - half, middle + half), BAND, pixel);
            }
            // with whether it was played and is heard
            let mut line: Option<(Rangef, (bool, bool))> = None;
            let draw_line = |mesh: &mut Mesh, line: Option<(Rangef, (bool, bool))>| {
                if let Some((x, (is_played, is_heard))) = line.filter(|_| far <= 0.5) {
                    strip(mesh, x, Rangef::new(middle - 0.75, middle + 0.75), faded(ink.gamma_multiply(alpha(is_played)), is_heard), pixel);
                }
            };
            for bar in bars {
                let x = Rangef::new(area.left() + bar.x, area.left() + bar.x + width);
                let kind = (bar.is_played, heard.contains(x.center()));
                if bar.is_known {
                    draw_line(&mut mesh, line.take());
                    let bump = kick * (1.0 - (x.center() - playhead).abs() / BUMP_REACH).max(0.0);
                    let height = ((bar.share * 0.74 + bump).min(0.94) * half).max(1.0);
                    let color = faded(ink.gamma_multiply(alpha(kind.0)), kind.1);
                    strip(&mut mesh, x, Rangef::new(middle - height, middle + height), color, pixel);
                } else if let Some((drawn, _)) = line.as_mut().filter(|(_, last)| *last == kind) {
                    drawn.max = x.max;
                } else {
                    // it goes on where the last one ended
                    let from = line.map_or(x.min, |(last, _)| last.max);
                    draw_line(&mut mesh, line.replace((Rangef::new(from, x.max), kind)));
                }
            }
            draw_line(&mut mesh, line);
            let both = Rangef::new(both.min.max(area.left() - GAP), both.max.min(reach.max - GAP).min(area.right() + GAP));
            if both.min < both.max {
                strip(&mut mesh, both, Rangef::new(middle + half - 2.0, middle + half), inks.sung, pixel);
            }
            painter.add(mesh);
            if is_over {
                self.envelopes.forget_before(span.id);
            }

            let room = reach.span() - TITLE_GAP;
            if far > 0.02 && room > 0.0 {
                let song = self.current.as_ref().filter(|_| is_current).or_else(|| self.queue.get(span.index));
                let Some(song) = song.filter(|song| song.id == span.id) else { continue };
                let title: String = song.title.chars().take(LONGEST_TITLE).map(|letter| if letter.is_control() { ' ' } else { letter }).collect();
                let format = TextFormat::simple(FontId::new(TITLE, ui::display_family()), Color32::PLACEHOLDER);
                let mut job = LayoutJob::single_section(title, format);
                job.wrap = TextWrapping::truncate_at_width(room);
                let galley = painter.layout_job(job);
                // the last one is the "…"
                if galley.elided && galley.rows.first().is_none_or(|row| row.glyphs.len() <= LEAST_LETTERS) {
                    continue;
                }
                // in a low area they come closer to the band, or they would meet what is below
                let below = (area.bottom() + 4.0 - middle - half).clamp(15.0, 20.0);
                let at = pos2(reach.min + GAP, middle + half + below).round_to_pixels(painter.pixels_per_point());
                let ink = if is_current { inks.sung } else { inks.text };
                draw_text(painter, galley, at, ink.gamma_multiply(far));
            }
        }
        if glides {
            self.stage.moves = true;
            ui::repaint_in(ctx, Duration::ZERO);
        }
    }

    /// Ends the glides of the songs that were not drawn in this pass: all of them, if the window is gone.
    pub(in crate::app) fn tidy_waves(&mut self, pass: Option<u64>) {
        self.stage.waves.retain(|song, (_, drawn_in)| {
            let is_drawn = pass == Some(*drawn_in);
            if !is_drawn {
                self.envelopes.forget_before(*song);
            }
            is_drawn
        });
    }

    fn draw_playhead(&self, painter: &Painter, scene: &Scene, bounds: &Bounds, inks: &Inks) {
        let Bounds { area, middle, half, pixel, playhead, far, .. } = *bounds;
        let mut mesh = Mesh::default();
        // on the queue level the titles are below the band
        let ends = Rangef::new(middle - half - 12.0, middle + half + 12.0 * (1.0 - far));
        strip(&mut mesh, Rangef::new(playhead - 1.5, playhead + 1.5), ends, inks.text, pixel);
        painter.add(mesh);
        let Some((_, seconds)) = scene.axis.at(self.stage.view.shown(&scene.now)) else { return };
        let time = lay_out(painter, &format_duration(seconds), FontId::new(TIME, ui::strong_family()));
        let right = playhead + BESIDE_PLAYHEAD;
        let x = if right + time.size().x > area.right() { playhead - BESIDE_PLAYHEAD - time.size().x } else { right };
        let at = pos2(x, middle - half - 4.0).round_to_pixels(painter.pixels_per_point());
        if let Some(baseline) = baseline(&time).filter(|_| scene.has_relief) {
            let letters = time.mesh_bounds.translate(at.to_vec2() - vec2(0.0, baseline));
            painter.rect_filled(letters.expand(5.0), 5.0, inks.shade);
        }
        draw_text(painter, time, at, inks.text);
    }

    fn draw_lyrics(&self, painter: &Painter, scene: &Scene, bounds: &Bounds, inks: &Inks) {
        let Bounds { area, middle, playhead, nearness, .. } = *bounds;
        let opacity = smoothstep(LYRICS_SEEN.0, LYRICS_SEEN.1, nearness) * self.stage.fade.opacity();
        if opacity <= 0.0 {
            return;
        }
        let ribbon = &self.stage.ribbon;
        let font = FontId::new(ribbon.font, ribbon::family());
        let time = self.stage.view.shown(&scene.now) + self.lyric_shift();
        let sung = inks.sung.gamma_multiply(opacity);
        let shown = |x: f32, width: f32| width > 0.0 && x < area.right() && x + width > area.left();
        match &ribbon.places {
            Places::Lines(starts) => {
                let lines = &self.lyrics_view.lines;
                let (from, to, part) = ribbon_at(lines, starts, time, ribbon.font);
                let active = active_line(lines, time);
                let pixels = painter.pixels_per_point();
                for (i, (text, (start, width))) in ribbon.texts.iter().zip(starts.iter().zip(&ribbon.widths)).enumerate() {
                    // a line rests on whole pixels, so that it is sharp, and glides from there to there
                    let [here, there] = [from, to].map(|run| (playhead + BEFORE_LINE - run + start).round_to_pixels(pixels));
                    let x = egui::lerp(here..=there, part);
                    if !shown(x, width * ribbon.font) {
                        continue;
                    }
                    let color = match active {
                        Some(active) if i == active && lines.get(i).is_some_and(|line| time < line.end) => sung,
                        Some(active) if i < active => inks.text.gamma_multiply(0.28 * opacity),
                        _ => inks.text.gamma_multiply(0.5 * opacity),
                    };
                    let galley = lay_out(painter, text, font.clone());
                    let y = (middle + 0.34 * ribbon.font).round_to_pixels(pixels);
                    if x == here || x == there {
                        draw_text(painter, galley, pos2(x, y), color);
                    } else {
                        let above = baseline(&galley).unwrap_or(0.0);
                        draw_scaled(painter, &galley, pos2(x, (y - above).round_to_pixels(pixels) + above), Vec2::splat(1.0), color);
                    }
                }
            }
            Places::Words { places, zoom } => {
                let points_per_second = self.stage.view.points_per_second();
                let scale = points_per_second / zoom;
                let y = (middle + 0.34 * ribbon.font * scale).round_to_pixels(painter.pixels_per_point());
                let [before, after] = [Rangef::new(f32::NEG_INFINITY, playhead), Rangef::new(playhead, f32::INFINITY)]
                    .map(|side| painter.with_clip_rect(painter.clip_rect().intersect(Rect::from_x_y_ranges(side, Rangef::EVERYTHING))));
                for (text, (placed, width)) in ribbon.texts.iter().zip(places.iter().zip(&ribbon.widths)) {
                    let x = playhead + (f64::from(placed.x * scale) - time * f64::from(points_per_second)) as f32;
                    let width = width * ribbon.font * scale * placed.stretch;
                    if !shown(x, width) {
                        continue;
                    }
                    let galley = lay_out(painter, text, font.clone());
                    // as wide as it was placed: that was an estimate
                    let scale = vec2(width / galley.size().x.max(1.0), scale);
                    if x < playhead {
                        draw_scaled(&before, &galley, pos2(x, y), scale, sung);
                    }
                    if x + width > playhead {
                        draw_scaled(&after, &galley, pos2(x, y), scale, inks.text.gamma_multiply(opacity));
                    }
                }
            }
        }
    }
}

fn find<'a>(placed: &[Placed<'a>], element: Element) -> Option<(&'a Piece, Rect)> {
    placed.iter().find_map(|Placed { cell, rect }| match &cell.what {
        What::Piece(piece) if piece.element == element => Some((piece, *rect)),
        _ => None,
    })
}

/// Where the timeline draws if its `drawing` lies in `outer`: inside its padding, and up to the edges of the
/// window where only padding is between them.
fn area_in<'a>(drawing: &Drawing, outer: Rect, window: Rect, placed: &[Placed<'a>]) -> Option<(&'a Piece, Rect)> {
    let (piece, rect) = find(placed, Element::Timeline)?;
    let mut area = inside(rect, &piece.style.padding, window.size());
    let [left, right] = is_free_to_edges(drawing, outer, window.size(), placed)?;
    if left {
        area.min.x = window.left();
    }
    if right {
        area.max.x = window.right();
    }
    Some((piece, area))
}

/// Whether nothing but padding lies left and right of the timeline in this `drawing`. A card ends where it ends.
fn is_free_to_edges(drawing: &Drawing, outer: Rect, window: Vec2, placed: &[Placed]) -> Option<[bool; 2]> {
    let inner = inside(outer, &drawing.padding, window);
    drawing.cells.iter().find_map(|cell| {
        let rect = super::place_of(placed, cell)?;
        let (style, is_free) = match &cell.what {
            What::Piece(piece) => (&piece.style, (piece.element == Element::Timeline).then_some([true; 2])?),
            What::Group(group, GroupStyle(style)) => (style, is_free_to_edges(group, rect, window, placed)?),
        };
        let touches = [rect.left() - inner.left(), inner.right() - rect.right()].map(|gap| gap < 0.5 && style.background.is_none());
        Some([is_free[0] && touches[0], is_free[1] && touches[1]])
    })
}

/// The song at `time`: its index in the queue, its id and the second to play it from.
fn on_axis(axis: &Axis, time: f64) -> Option<(usize, u64, f64)> {
    let (span, seconds) = axis.at(time)?;
    let seconds = if span.has_length { seconds.min(span.length - BEFORE_END).max(0.0) } else { 0.0 };
    Some((span.index, span.id, seconds))
}

/// The same after the queue has changed.
fn moved((index, _, seconds): (usize, u64, f64), before: &Axis, after: &Axis) -> Option<(usize, u64, f64)> {
    same_entry(before, index, after).map(|span| (span.index, span.id, seconds))
}

pub fn pressed_at(event: &Event) -> Option<Pos2> {
    match event {
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, .. } => Some(*pos),
        _ => None,
    }
}

/// The points that `event` scrolls up. Sideways and with a key held, the wheel is for something else.
fn wheel(event: &Event, page: f32) -> f32 {
    let Event::MouseWheel { unit, delta, modifiers } = event else { return 0.0 };
    if modifiers.any() || delta.x.abs() > delta.y.abs() {
        return 0.0;
    }
    match unit {
        MouseWheelUnit::Point => delta.y,
        MouseWheelUnit::Line => delta.y * NOTCH,
        MouseWheelUnit::Page => delta.y * page,
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::mpsc::{Receiver, Sender};
    use std::time::Duration;

    use eframe::egui::{pos2, vec2, Color32, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, Shape, Vec2};

    use super::super::detail::tests::{detailed, load, play};
    use super::super::stage::Scene;
    use super::super::tests::flood;
    use super::*;
    use crate::app::jam::tests::in_jam;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::audio::{Audio, AudioCmd, AudioEv};
    use crate::beat::{Grid, Shape as Beats};
    use crate::config::Motion;
    use crate::envelope::value;
    use crate::jam::room::Op;
    use crate::model::{Lyrics, StreamInfo};
    use crate::net::Ev;
    use crate::relief_gl::State;
    use crate::theme::read::read;
    use crate::timeline::{Level, Wish};
    use crate::transition::{Follow, Kind, Mix, TransitionMode};
    use crate::ui::icons;
    use crate::words::tests::{curve, starts as word_starts, with_words};

    pub const VIEW: &str = "padding = 0\ncolumns = [\"1fr\"]\nrows = [\"60\", \"1fr\", \"27vh\", \"60\"]\nrow_gap = 0\nlayout = \"\"\"\nlevels\nrelief\ntimeline\ntabs\n\"\"\"\n[detail.tabs]\nstyle = \"drawer\"\n";
    const ALONE: &str = "padding = 0\ncolumns = [\"1fr\"]\nrows = [\"60\", \"1fr\", \"27vh\"]\nrow_gap = 0\nlayout = \"\"\"\nlevels\ntitle\ntimeline\n\"\"\"\n";

    /// Paused at 100 of 200 s in the second of four songs, with everything at rest on this level.
    fn on(level: Option<Level>, view: &str) -> TestApp {
        let mut test = detailed(view);
        for id in 1..=4 {
            load(&mut test, id, 750);
        }
        test.app.stage.painter.set_state(State::Works);
        test.step = 1.0 / 60.0;
        if let Some(level) = level {
            test.app.stage.view.wish(Wish::Level(level));
        }
        frames(&mut test, 400);
        test
    }

    fn frames(test: &mut TestApp, count: usize) -> Drawn {
        for _ in 1..count {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    fn listen(test: &mut TestApp) -> (Receiver<AudioCmd>, Sender<AudioEv>) {
        let (audio, asked, events) = Audio::watched();
        test.app.audio = audio;
        (asked, events)
    }

    fn seeks(asked: &Receiver<AudioCmd>) -> Vec<f64> {
        asked.try_iter().filter_map(|cmd| if let AudioCmd::Seek(at) = cmd { Some(at) } else { None }).collect()
    }

    fn scene(test: &TestApp) -> &Scene {
        test.app.stage.scene.as_ref().expect("there is no timeline")
    }

    fn level(test: &TestApp) -> Level {
        test.app.stage.view.level(scene(test).zooms)
    }

    fn playhead(test: &TestApp) -> f32 {
        scene(test).playhead(&test.app.stage.view)
    }

    /// Where a second of the current song is, half way up the timeline.
    fn at(test: &TestApp, time: f64) -> Pos2 {
        let scene = scene(test);
        pos2(scene.area.left() + test.app.stage.view.x_of(time, &scene.now, scene.zooms), scene.area.center().y)
    }

    fn button(pos: Pos2, pressed: bool) -> Vec<Event> {
        vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]
    }

    pub fn started(id: u64) -> AudioEv {
        AudioEv::Started {
            track: Box::new(song(id)),
            duration: 200.0,
            quality: String::new(),
            auto: true,
            fade: 0.0,
            playing: true,
            start: 0.0,
            codec: None,
            rate: 44100,
            channels: 2,
            bits: None,
            decoded_rate: 44100,
            loudness: None,
            out_rate: 44100,
            out_format: String::new(),
        }
    }

    fn timed(lines: &[(f64, &str)]) -> Lyrics {
        Lyrics { word_times: Vec::new(), plain: String::new(), synced: lines.iter().map(|(at, line)| (*at, (*line).into())).collect() }
    }

    fn answer(test: &mut TestApp, track_id: u64, lyrics: Lyrics) {
        test.events.send(Ev::Lyrics { track_id, lyrics: Some(lyrics) }).unwrap();
        test.frame(vec![]);
    }

    /// Everything that was painted as a strip with soft edges, and its colour.
    pub fn strips(drawn: &Drawn) -> Vec<(Rect, Color32)> {
        let meshes = drawn.shapes.iter().filter_map(|clipped| if let Shape::Mesh(mesh) = &clipped.shape { Some(mesh) } else { None });
        let strips = meshes.filter(|mesh| mesh.vertices.len() % 8 == 0).flat_map(|mesh| {
            mesh.vertices.chunks(8).map(|v| {
                let left = f32::midpoint(v[0].pos.x, v[2].pos.x);
                let right = f32::midpoint(v[4].pos.x, v[6].pos.x);
                (Rect::from_min_max(pos2(left, v[0].pos.y), pos2(right, v[1].pos.y)), v[2].color)
            })
        });
        strips.collect()
    }

    /// The size and the colour of each `text`.
    fn inks(drawn: &Drawn, text: &str) -> Vec<(f32, Color32)> {
        let texts = drawn.shapes.iter().filter_map(|clipped| if let Shape::Text(shape) = &clipped.shape { Some(shape) } else { None });
        let texts = texts.filter(|shape| shape.galley.text() == text);
        texts.map(|shape| (shape.galley.job.sections[0].format.font_id.size, shape.override_text_color.unwrap_or_default())).collect()
    }

    #[test]
    fn a_click_seeks_in_the_song() {
        let mut test = on(Some(Level::Song), VIEW);
        test.app.duration = 226.0;
        frames(&mut test, 200);
        let (asked, _events) = listen(&mut test);
        let place = pos2(playhead(&test) + 115.2, at(&test, 0.0).y);
        test.click(place);
        let sent = seeks(&asked);
        assert!(sent.len() == 1 && (sent[0] - 122.6).abs() < 0.1, "{sent:?}");
        assert_eq!(test.app.position, sent[0]);
    }

    #[test]
    fn a_click_on_the_next_song_starts_it_there() {
        let mut test = on(Some(Level::Queue), VIEW);
        let (asked, _events) = listen(&mut test);
        let place = at(&test, 200.0 + 200.0 / 3.0);
        test.click(place);
        assert_eq!((test.app.queue_index, test.app.current.as_ref().unwrap().id), (2, 3));
        assert!((test.app.position - 200.0 / 3.0).abs() < 1.0, "{}", test.app.position);
        test.events.send(Ev::Stream { track_id: 3, info: StreamInfo::default(), preload: false }).unwrap();
        test.frame(vec![]);
        let starts: Vec<f64> = asked.try_iter().filter_map(|cmd| if let AudioCmd::Load { start_at, .. } = cmd { Some(start_at) } else { None }).collect();
        assert!(starts.len() == 1 && (starts[0] - 200.0 / 3.0).abs() < 1.0, "{starts:?}");
    }

    #[test]
    fn a_drag_seeks_when_let_go_and_not_before() {
        let mut test = on(Some(Level::Song), VIEW);
        let (asked, _events) = listen(&mut test);
        let from = at(&test, 110.0);
        test.frame(button(from, true));
        for moved in [4.0, 30.0, 60.0, 100.0] {
            test.frame(vec![Event::PointerMoved(from - vec2(moved, 0.0))]);
            assert_eq!(test.app.scrubbing, moved > 6.0, "{moved}");
        }
        assert_eq!(seeks(&asked), Vec::<f64>::new());
        let goal = 100.0 + 100.0 / 5.76;
        assert!((scene(&test).now.time - goal).abs() < 0.01 && (test.app.scrub - goal).abs() < 0.01, "{}", scene(&test).now.time);
        assert!((at(&test, 110.0).x - (from.x - 100.0)).abs() < 0.1, "what was grabbed stays under the pointer");
        test.frame(button(from - vec2(100.0, 0.0), false));
        assert!((scene(&test).now.time - goal).abs() < 0.01, "it does not go back for a frame");
        frames(&mut test, 3);
        let sent = seeks(&asked);
        assert!(sent.len() == 1 && (sent[0] - goal).abs() < 0.01, "{sent:?}");
        assert!(!test.app.scrubbing);
    }

    #[test]
    fn a_drag_seeks_once_even_if_another_button_is_still_down() {
        let mut test = on(Some(Level::Song), VIEW);
        let (asked, _events) = listen(&mut test);
        let (from, to) = (at(&test, 110.0), at(&test, 90.0));
        test.frame(button(from, true));
        test.frame(vec![Event::PointerMoved(to)]);
        test.frame(vec![Event::PointerButton { pos: to, button: PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE }]);
        test.frame(button(to, false));
        frames(&mut test, 5);
        assert_eq!(seeks(&asked).len(), 1);
        assert!(!test.app.scrubbing);
    }

    #[test]
    fn a_drag_on_the_queue_follows_the_pointer() {
        let mut test = on(Some(Level::Queue), VIEW);
        let (asked, _events) = listen(&mut test);
        let (from, to) = (at(&test, 20.0), at(&test, 150.0));
        test.frame(button(from, true));
        test.frame(vec![Event::PointerMoved(to)]);
        assert!((playhead(&test) - to.x).abs() < 0.1, "{} {}", playhead(&test), to.x);
        test.frame(button(to, false));
        frames(&mut test, 3);
        let sent = seeks(&asked);
        assert!(sent.len() == 1 && (sent[0] - 150.0).abs() < 0.5, "{sent:?}");
    }

    #[test]
    fn a_drag_does_not_outlive_its_song() {
        let mut test = on(Some(Level::Song), VIEW);
        let (asked, events) = listen(&mut test);
        let from = at(&test, 110.0);
        test.frame(button(from, true));
        test.frame(vec![Event::PointerMoved(from - vec2(80.0, 0.0))]);
        assert!(test.app.scrubbing);
        test.app.preload = Some((2, None, 3));
        events.send(started(3)).unwrap();
        test.frame(vec![Event::PointerMoved(from - vec2(90.0, 0.0))]);
        assert!(!test.app.scrubbing);
        test.frame(button(from - vec2(90.0, 0.0), false));
        frames(&mut test, 3);
        assert_eq!(seeks(&asked), Vec::<f64>::new());
        assert_eq!(test.app.queue_index, 2);
    }

    #[test]
    fn a_drag_across_the_end_starts_the_next_song() {
        let mut test = on(Some(Level::Lyrics), VIEW);
        test.app.position = 190.0;
        frames(&mut test, 200);
        let from = at(&test, 190.5);
        test.frame(button(from, true));
        for part in [0.3, 1.0] {
            test.frame(vec![Event::PointerMoved(from - vec2(part * 13.0 * 235.0, 0.0))]);
        }
        assert_eq!(test.app.scrub, 200.0, "the time in the player ends with the song");
        test.frame(button(from - vec2(13.0 * 235.0, 0.0), false));
        test.frame(vec![]);
        assert_eq!(test.app.queue_index, 2);
        assert!((test.app.position - 3.0).abs() < 0.05, "{}", test.app.position);
    }

    #[test]
    fn a_gapless_change_moves_on_without_a_jump() {
        let mut test = on(Some(Level::Song), VIEW);
        let (_asked, events) = listen(&mut test);
        (test.app.position, test.app.playing) = (200.0, true);
        frames(&mut test, 200);
        let before = (playhead(&test), at(&test, 200.0).x);
        test.app.preload = Some((2, None, 3));
        events.send(started(3)).unwrap();
        test.frame(vec![]);
        assert_eq!(scene(&test).axis.spans[scene(&test).axis.current].id, 3);
        let after = (playhead(&test), at(&test, 0.0).x);
        assert_eq!(before.0, after.0);
        assert!((before.1 - after.1).abs() < 0.5, "{before:?} {after:?}");
    }

    #[test]
    fn a_mix_glides_forward_over_the_parts_that_are_left_out() {
        let mut test = on(Some(Level::Song), VIEW);
        let (_asked, events) = listen(&mut test);
        (test.app.position, test.app.playing) = (184.0, true);
        frames(&mut test, 200);
        // how far the playhead is from the beginning of the next song
        let away = |test: &TestApp| {
            let scene = scene(test);
            let next = scene.axis.spans.iter().find(|span| span.id == 3).unwrap();
            playhead(test) - scene.reach(&test.app.stage.view, next).min
        };
        let mut before = away(&test);
        test.app.preload = Some((2, None, 3));
        let mut event = started(3);
        if let AudioEv::Started { start, .. } = &mut event {
            *start = 21.5;
        }
        events.send(event).unwrap();
        for n in 0..200 {
            test.frame(vec![]);
            let now = away(&test);
            assert!((-0.5..150.0).contains(&(now - before)), "frame {n}: from {before} to {now}");
            before = now;
        }
        assert!((at(&test, 21.5).x - playhead(&test)).abs() < 12.0, "it is there: {}", at(&test, 21.5).x);
    }

    #[test]
    fn escape_ends_a_drag_without_seeking() {
        let mut test = on(Some(Level::Song), VIEW);
        let (asked, _events) = listen(&mut test);
        let from = at(&test, 110.0);
        test.frame(button(from, true));
        test.frame(vec![Event::PointerMoved(from - vec2(80.0, 0.0))]);
        let escape = |pressed| Event::Key { key: Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        test.frame(vec![escape(true)]);
        assert!(test.app.now_open && !test.app.scrubbing);
        test.frame(vec![escape(false), Event::PointerMoved(from - vec2(90.0, 0.0))]);
        test.frame(button(from - vec2(90.0, 0.0), false));
        frames(&mut test, 3);
        assert_eq!(seeks(&asked), Vec::<f64>::new());
        assert_eq!(scene(&test).now.time, 100.0);
        test.frame(vec![escape(true)]);
        assert!(!test.app.now_open);
    }

    #[test]
    fn a_press_seeks_where_it_was_and_not_where_the_pointer_is() {
        let mut test = on(Some(Level::Queue), VIEW);
        let (asked, _events) = listen(&mut test);
        let place = at(&test, 50.0);
        let beside = place + vec2(5.0, 0.0);
        test.frame(vec![Event::PointerMoved(place)]);
        test.frame([button(place, true), vec![Event::PointerMoved(beside)]].concat());
        test.frame(button(beside, false));
        let sent = seeks(&asked);
        assert!(sent.len() == 1 && (sent[0] - 50.0).abs() < 0.1, "{sent:?}");
    }

    #[test]
    fn a_drag_within_one_frame_seeks() {
        let mut test = on(Some(Level::Song), VIEW);
        let (asked, _events) = listen(&mut test);
        let from = at(&test, 110.0);
        test.frame(button(from, true));
        test.frame(button(from - vec2(100.0, 0.0), false));
        frames(&mut test, 3);
        let sent = seeks(&asked);
        assert!(sent.len() == 1 && (sent[0] - (100.0 + 100.0 / 5.76)).abs() < 0.01, "{sent:?}");
        assert!(!test.app.scrubbing);
    }

    #[test]
    fn a_drag_goes_on_when_an_earlier_song_is_removed() {
        for ids in [[1, 2, 3, 4], [2, 2, 2, 2]] {
            let mut test = on(Some(Level::Song), VIEW);
            test.app.queue = ids.map(song).into();
            frames(&mut test, 2);
            let (asked, _events) = listen(&mut test);
            let from = at(&test, 110.0);
            test.frame(button(from, true));
            test.frame(vec![Event::PointerMoved(from - vec2(80.0, 0.0))]);
            test.app.queue_remove(0);
            test.frame(vec![Event::PointerMoved(from - vec2(100.0, 0.0))]);
            assert!(test.app.scrubbing, "{ids:?}");
            test.frame(button(from - vec2(100.0, 0.0), false));
            let sent = seeks(&asked);
            assert!(sent.len() == 1 && (sent[0] - (100.0 + 100.0 / 5.76)).abs() < 0.01, "{ids:?} {sent:?}");
        }
    }

    #[test]
    fn a_drag_ends_when_the_same_song_comes_again() {
        let mut test = on(Some(Level::Song), VIEW);
        test.app.queue = [2, 2, 2, 2].map(song).into();
        frames(&mut test, 2);
        let (_asked, events) = listen(&mut test);
        let from = at(&test, 110.0);
        test.frame(button(from, true));
        test.frame(vec![Event::PointerMoved(from - vec2(80.0, 0.0))]);
        assert!(test.app.scrubbing);
        test.app.preload = Some((2, None, 2));
        events.send(started(2)).unwrap();
        test.frame(vec![]);
        assert!(!test.app.scrubbing);
    }

    #[test]
    fn a_drag_and_a_click_play_the_song_that_was_seen() {
        for is_drag in [true, false] {
            let mut test = on(Some(Level::Queue), VIEW);
            let (from, to) = (at(&test, 100.0), at(&test, 450.0));
            if is_drag {
                test.frame(button(from, true));
                test.frame(vec![Event::PointerMoved(to)]);
            } else {
                test.frame(button(to, true));
            }
            test.app.queue_remove(2);
            test.frame(button(to, false));
            assert_eq!((test.app.queue_index, test.app.current.as_ref().unwrap().id), (2, 4), "drag: {is_drag}");
            assert!((test.app.position - 50.0).abs() < 1.0, "{}", test.app.position);
        }
    }

    #[test]
    fn a_late_report_does_not_take_the_playhead_back() {
        let mut test = on(Some(Level::Song), VIEW);
        let (_asked, events) = listen(&mut test);
        test.app.playing = true;
        let place = at(&test, 130.0);
        test.click(place);
        // the player reports the very place that it was sent to first
        let sought = test.app.position;
        let mut last = sought;
        for position in [100.2, sought, sought + 0.8] {
            events.send(AudioEv::Progress { position, duration: 200.0 }).unwrap();
            for _ in 0..20 {
                test.frame(vec![]);
                let time = scene(&test).now.time;
                assert!((last..132.0).contains(&time), "{time} after {last}, the player says {position}");
                assert!((test.app.heard_position() - time).abs() < 0.1, "the lyrics are elsewhere");
                last = time;
            }
        }
    }

    #[test]
    fn the_playhead_is_where_the_ear_is() {
        let mut test = on(Some(Level::Song), VIEW);
        let (_asked, events) = listen(&mut test);
        test.app.playing = true;
        let audible_at = std::time::Instant::now() + Duration::from_secs(2);
        events.send(AudioEv::Timing { position: 110.0, audible_at }).unwrap();
        events.send(AudioEv::Progress { position: 110.0, duration: 200.0 }).unwrap();
        test.frame(vec![]);
        let time = scene(&test).now.time;
        let heard = 110.0 - (audible_at - test.app.frame_at).as_secs_f64();
        assert!((time - heard).abs() < 1e-3, "{time}, {heard} is heard");
        assert_eq!(test.app.position, 110.0);
    }

    fn starts(asked: &Receiver<AudioCmd>) -> Vec<f64> {
        asked.try_iter().filter_map(|cmd| if let AudioCmd::Load { start_at, .. } = cmd { Some(start_at) } else { None }).collect()
    }

    #[test]
    fn a_click_while_the_song_loads_is_where_it_starts() {
        let mut test = on(Some(Level::Queue), VIEW);
        let (asked, events) = listen(&mut test);
        let place = at(&test, 250.0);
        test.click(place);
        frames(&mut test, 400);
        let place = at(&test, 150.0);
        test.click(place);
        test.events.send(Ev::Stream { track_id: 3, info: StreamInfo::default(), preload: false }).unwrap();
        test.frame(vec![]);
        let sent = starts(&asked);
        assert!(sent.len() == 1 && (sent[0] - 150.0).abs() < 1.0, "{sent:?}");

        // the player has begun before it has read the next one
        let place = at(&test, 80.0);
        test.click(place);
        let AudioEv::Started { track, quality, out_format, .. } = started(3) else { unreachable!() };
        let event = AudioEv::Started { track, duration: 200.0, quality, auto: false, fade: 0.0, playing: true, start: 150.0, codec: None, rate: 44100, channels: 2, bits: None, decoded_rate: 44100, loudness: None, out_rate: 44100, out_format };
        events.send(event).unwrap();
        test.frame(vec![]);
        assert!((scene(&test).now.time - 80.0).abs() < 1.0, "{}", scene(&test).now.time);
    }

    /// The player can have gone on to the preloaded song before it reads what was clicked.
    #[test]
    fn a_song_that_starts_by_itself_does_not_undo_the_click() {
        let mut test = on(Some(Level::Queue), VIEW);
        let (asked, events) = listen(&mut test);
        let place = at(&test, 250.0);
        test.click(place);
        let kept = test.app.start_seek.unwrap();
        assert!((kept - 50.0).abs() < 1.0, "{kept}");
        let AudioEv::Started { track, quality, out_format, .. } = started(3) else { unreachable!() };
        let event = AudioEv::Started { track, duration: 200.0, quality, auto: true, fade: 0.0, playing: true, start: 0.0, codec: None, rate: 44100, channels: 2, bits: None, decoded_rate: 44100, loudness: None, out_rate: 44100, out_format };
        events.send(event).unwrap();
        test.frame(vec![]);
        assert_eq!((test.app.position, test.app.start_seek, test.app.loading), (kept, Some(kept), Some(3)));
        test.events.send(Ev::Stream { track_id: 3, info: StreamInfo::default(), preload: false }).unwrap();
        test.frame(vec![]);
        assert_eq!(starts(&asked), [kept]);
    }

    #[test]
    fn another_song_can_be_clicked_when_this_one_cannot_be_sought_in() {
        type Change = fn(&mut App);
        let changes: [(&str, Change); 2] = [("it is over", App::stop_at_end), ("it has no length", |app| app.duration = 0.0)];
        for (what, change) in changes {
            let mut test = on(Some(Level::Queue), VIEW);
            change(&mut test.app);
            frames(&mut test, 400);
            let (asked, _events) = listen(&mut test);
            let before = test.app.position;
            let place = at(&test, 50.0);
            test.click(place);
            assert_eq!((seeks(&asked), test.app.position), (vec![], before), "{what}");
            let next = scene(&test).axis.spans[2].start + 50.0;
            let place = at(&test, next);
            test.click(place);
            assert_eq!(test.app.queue_index, 2, "{what}");
            assert!((test.app.position - 50.0).abs() < 1.0, "{what}: {}", test.app.position);
        }
    }

    #[test]
    fn a_click_that_ends_after_the_last_song_seeks_nothing() {
        let mut test = on(Some(Level::Queue), VIEW);
        let (asked, _events) = listen(&mut test);
        let place = at(&test, 50.0);
        test.frame(button(place, true));
        test.app.stop_at_end();
        let end = test.app.position;
        test.frame(button(place, false));
        frames(&mut test, 2);
        assert_eq!((seeks(&asked), test.app.position), (vec![], end));

        test.app.finished = false;
        let place = at(&test, scene(&test).axis.spans[2].start + 50.0);
        test.frame(button(place, true));
        test.app.stop_at_end();
        test.frame(button(place, false));
        assert_eq!(test.app.queue_index, 2, "another song plays all the same");
    }

    fn words(from: f64) -> Lyrics {
        Lyrics { word_times: vec![vec![(from, from + 0.4), (from + 0.5, from + 1.0)]], plain: String::new(), synced: vec![(from, "one two".into())] }
    }

    #[test]
    fn the_view_stays_while_the_next_songs_lyrics_are_on_their_way() {
        let mut test = on(Some(Level::Lyrics), VIEW);
        answer(&mut test, 2, words(100.0));
        frames(&mut test, 300);
        let zoom = test.app.stage.view.points_per_second();
        let stays = |test: &mut TestApp| {
            for frame in 0..60 {
                test.frame(vec![]);
                let now = test.app.stage.view.points_per_second();
                assert!((now / zoom - 1.0).abs() < 0.01, "{now} after {zoom} in frame {frame}");
                assert_eq!(level(test), Level::Lyrics);
            }
        };
        play(&mut test, 3);
        stays(&mut test);
        answer(&mut test, 3, words(10.0));
        stays(&mut test);
        play(&mut test, 4);
        stays(&mut test);
        answer(&mut test, 4, Lyrics::default());
        assert_eq!(level(&test), Level::Song);
    }

    #[test]
    fn lyrics_that_never_arrive_are_not_waited_for_for_ever() {
        let mut test = on(Some(Level::Lyrics), VIEW);
        play(&mut test, 3);
        frames(&mut test, 180);
        assert_eq!(level(&test), Level::Lyrics);
        frames(&mut test, 120);
        assert_eq!(level(&test), Level::Song);
        answer(&mut test, 3, words(10.0));
        assert_eq!(level(&test), Level::Lyrics);
    }

    #[test]
    fn nothing_is_said_of_lyrics_that_nobody_knows() {
        let mut test = detailed(VIEW);
        test.step = 1.0 / 60.0;
        play(&mut test, 3);
        let place = frames(&mut test, 3).texts("Lyrics")[0].center();
        test.frame(vec![Event::PointerMoved(place)]);
        let drawn = frames(&mut test, 60);
        assert!(!drawn.contains("This song has no timed lyrics"));
        let drawn = frames(&mut test, 300);
        assert!(!drawn.contains("This song has no timed lyrics") && drawn.contains("The lyrics have not arrived"));
        answer(&mut test, 3, Lyrics::default());
        assert!(frames(&mut test, 3).contains("This song has no timed lyrics"));
    }

    #[test]
    fn the_text_has_its_size_from_the_first_frame_on() {
        let view = "padding = 0\ncolumns = [\"60vw\", \"1fr\"]\nrows = [\"60\", \"1fr\", \"27vh\"]\nrow_gap = 0\ncolumn_gap = 0\nlayout = \"\"\"\nlevels levels\ntitle title\ntimeline artist\n\"\"\"\n";
        let mut test = on(Some(Level::Lyrics), view);
        answer(&mut test, 2, timed(&[(0.0, "A line that is much longer than the others and has to be small"), (100.0, "Beta")]));
        frames(&mut test, 5);
        for width in [1440.0, 1000.0] {
            test.app.now_open = false;
            test.window.x = width;
            frames(&mut test, 3);
            test.app.now_open = true;
            let sizes: Vec<f32> = (0..5).map(|_| { test.frame(vec![]); test.app.stage.ribbon.font }).collect();
            assert!(sizes.iter().all(|size| *size == sizes[4]), "{sizes:?}");
        }
    }

    #[test]
    fn titles_have_one_size_and_keep_apart() {
        let mut test = on(Some(Level::Queue), VIEW);
        let title = |id: u64| if id == 5 { "Go".to_owned() } else { format!("Title {id} is longer than its song") };
        test.app.queue = (1..=9).map(|id| crate::model::Track { duration: if id == 4 { 8 } else { 200 }, title: title(id), ..song(id) }).collect();
        test.app.current = Some(test.app.queue[1].clone());
        let drawn = frames(&mut test, 400);
        let of = |id: u64| {
            let texts = drawn.shapes.iter().filter_map(|clipped| if let Shape::Text(shape) = &clipped.shape { Some(shape) } else { None });
            texts.filter(|shape| shape.galley.text() == title(id)).map(|shape| shape.visual_bounding_rect()).collect::<Vec<_>>()
        };
        assert!(inks(&drawn, &title(3)).iter().all(|(size, _)| *size == 14.0), "{:?}", inks(&drawn, &title(3)));
        assert_eq!((of(4).len(), of(5).len()), (0, 1), "one has no room");
        let shown: Vec<Rect> = [1, 2, 3, 5, 6, 7, 8, 9].iter().flat_map(|id| of(*id)).filter(|rect| rect.top() > scene(&test).area.center().y).collect();
        assert_eq!(shown.len(), 8);
        // a letter does not fill the place it takes
        assert!(shown.windows(2).all(|pair| (9.0..40.0).contains(&(pair[1].left() - pair[0].right())) || pair[0].width() < 40.0), "{shown:?}");
        assert!(shown.iter().filter(|rect| rect.width() > 40.0).all(|rect| (rect.height() - shown[0].height()).abs() < 4.0));
    }

    fn ids(test: &TestApp) -> (Vec<u64>, usize) {
        let axis = test.app.axis();
        (axis.spans.iter().map(|span| span.id).collect(), axis.current)
    }

    #[test]
    fn the_axis_follows_the_shuffled_order() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        assert_eq!(ids(&test), (vec![1, 2, 3, 4], 1));
        (test.app.cfg.shuffle, test.app.shuffle_order, test.app.shuffle_pos) = (true, vec![3, 1, 0, 2], 1);
        assert_eq!(ids(&test), (vec![4, 2, 1, 3], 1));
        assert_eq!(test.app.axis().spans.iter().map(|span| span.index).collect::<Vec<_>>(), [3, 1, 0, 2]);
    }

    #[test]
    fn the_axis_shows_at_most_150_songs_after_the_current_one() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.queue = (1..=400).map(song).collect();
        (test.app.queue_index, test.app.current) = (10, Some(song(11)));
        let (ids, current) = ids(&test);
        assert_eq!((ids.first(), ids.last(), ids.len(), current), (Some(&10), Some(&161), 152, 1));
    }

    #[test]
    fn the_axis_of_one_song_has_no_neighbours() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.current = Some(song(9));
        assert_eq!(ids(&test), (vec![9], 0), "it is not in the queue");
        (test.app.queue, test.app.queue_index) = (vec![song(9)], 0);
        assert_eq!(ids(&test), (vec![9], 0));
        test.app.current = None;
        assert_eq!(ids(&test), (vec![], 0));
    }

    #[test]
    fn a_room_that_is_ahead_leaves_the_axis_on_the_song_that_plays() {
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.queue_index = 2;
        assert_eq!(ids(&test), (vec![1, 2, 3, 4], 1));
        assert_eq!(test.app.axis().spans[1].index, 1);
    }

    #[test]
    fn the_view_opens_on_lyrics_if_the_song_has_timed_ones() {
        let test = on(None, VIEW);
        assert_eq!(level(&test), Level::Lyrics);
        assert_eq!(test.app.stage.view.nearness(scene(&test).zooms), 1.0);
        let mut test = on(Some(Level::Queue), VIEW);
        test.app.now_open = false;
        frames(&mut test, 2);
        test.app.now_open = true;
        frames(&mut test, 2);
        assert_eq!(level(&test), Level::Lyrics, "each opening starts anew");
    }

    #[test]
    fn lyrics_that_arrive_later_move_an_untouched_view_there() {
        let mut test = detailed(VIEW);
        answer(&mut test, 2, Lyrics { plain: "Only words".into(), ..Lyrics::default() });
        frames(&mut test, 100);
        assert_eq!(level(&test), Level::Song);
        assert!(test.app.stage.view.nearness(scene(&test).zooms) < 0.7);
        answer(&mut test, 2, timed(&[(0.0, "Alpha")]));
        frames(&mut test, 100);
        assert_eq!(level(&test), Level::Lyrics);
        assert_eq!(test.app.stage.view.nearness(scene(&test).zooms), 1.0);
    }

    #[test]
    fn a_chosen_level_stays() {
        let mut test = on(None, VIEW);
        let place = test.frame(vec![]).texts("Song")[0].center();
        test.click(place);
        assert_eq!(level(&test), Level::Song);
        answer(&mut test, 2, timed(&[(0.0, "Alpha")]));
        frames(&mut test, 3);
        assert_eq!(level(&test), Level::Song);
        play(&mut test, 3);
        test.frame(vec![]);
        answer(&mut test, 3, timed(&[(0.0, "Alpha")]));
        frames(&mut test, 3);
        assert_eq!(level(&test), Level::Song);
        let place = test.frame(vec![]).texts("Queue")[0].center();
        test.click(place);
        assert_eq!(level(&test), Level::Queue);
    }

    #[test]
    fn the_lyrics_level_is_greyed_out_without_timed_lyrics() {
        let mut test = on(None, VIEW);
        answer(&mut test, 2, Lyrics { plain: "Only words".into(), ..Lyrics::default() });
        let drawn = frames(&mut test, 30);
        let places = drawn.texts("Lyrics");
        assert_eq!((places.len(), drawn.texts("Full lyrics").len()), (1, 1), "the tab has another name");
        test.click(places[0].center());
        assert_eq!(level(&test), Level::Song);
        // egui says nothing about what was just clicked
        let hint_after = |test: &mut TestApp, x| {
            frames(test, 60);
            test.frame(vec![Event::PointerMoved(places[0].center() + vec2(x, 0.0))]);
            frames(test, 60).contains("This song has no timed lyrics")
        };
        assert!(hint_after(&mut test, 1.0));
        answer(&mut test, 2, timed(&[(0.0, "Alpha")]));
        test.click(places[0].center());
        assert!(!hint_after(&mut test, 2.0));
        assert_eq!(level(&test), Level::Lyrics);
    }

    #[test]
    fn the_sung_line_begins_at_the_playhead() {
        for view in [VIEW, ALONE] {
            let mut test = on(Some(Level::Lyrics), view);
            test.app.position = 99.07;
            let drawn = frames(&mut test, 100);
            let lines = drawn.texts("Beta");
            assert_eq!(lines.len(), 1);
            let left = lines[0].left() - playhead(&test);
            // the letter itself begins a little further right
            assert!((13.0..22.0).contains(&left), "{left}");
            assert_eq!(inks(&drawn, "Beta")[0].1, look().accent);
            assert!(drawn.texts("Alpha").iter().all(|line| line.right() < playhead(&test)));
        }
    }

    #[test]
    fn a_word_begins_at_the_playhead_when_it_is_sung() {
        let mut test = on(None, VIEW);
        let words = Lyrics { word_times: vec![vec![(90.0, 90.5), (100.0, 100.6), (102.0, 103.0)]], plain: String::new(), synced: vec![(90.0, "one two three".into())] };
        answer(&mut test, 2, words);
        test.app.position = 100.0;
        let drawn = frames(&mut test, 300);
        let left = drawn.texts("two")[0].left() - playhead(&test);
        assert!((-1.0..6.0).contains(&left), "{left}");
        assert!(drawn.texts("three")[0].left() > playhead(&test) + 200.0);
        test.app.position = 100.3;
        let inks = inks(&frames(&mut test, 100), "two");
        assert_eq!(inks.len(), 2, "the part that was sung and the rest");
        assert_ne!(inks[0].1, inks[1].1);
    }

    #[test]
    fn a_line_glides_between_the_pixels_and_stands_on_them() {
        let mut test = on(Some(Level::Lyrics), VIEW);
        test.app.playing = false;
        answer(&mut test, 2, timed(&[(100.0, "Delta"), (104.0, "Omega")]));
        test.app.position = 102.0;
        frames(&mut test, 300);
        // where the text lies, and whether egui puts it on whole pixels
        let mut omega = |position: f64, count: usize| {
            test.app.position = position;
            let drawn = frames(&mut test, count);
            let shape = drawn.shapes.iter().find_map(|clipped| match &clipped.shape {
                Shape::Text(shape) if shape.galley.text() == "Omega" => Some(shape.clone()),
                _ => None,
            });
            let shape = shape.expect("the line is not there");
            let is_whole = shape.pos != Pos2::ZERO;
            (shape.pos.round_to_pixels(1.0) + shape.galley.mesh_bounds.min.to_vec2(), is_whole)
        };
        let (to, from) = (omega(104.5, 300), omega(104.0 - 0.45, 300));
        assert!(from.1 && to.1, "it stands and is sharp");
        assert!(from.0.x - to.0.x > 50.0, "{from:?} {to:?}");
        let glide: Vec<Pos2> = (1..108).map(|frame| omega(104.0 - 0.45 + f64::from(frame) / 240.0, 1).0).collect();
        let all = [&[from.0][..], &glide[..], &[to.0][..]].concat();
        assert!(all.windows(2).all(|pair| pair[1].x < pair[0].x), "a frame shows no movement: {all:?}");
        let [first, last] = [all[0].x - all[1].x, all[107].x - all[108].x];
        assert!(first < 0.2 && last < 0.2, "it snaps by {first} and {last}");
        assert!(all.iter().all(|at| (at.y - to.0.y).abs() < 1e-3), "it moves up or down");
    }

    #[test]
    fn the_lyrics_follow_the_offset_from_the_settings() {
        let mut test = on(Some(Level::Lyrics), VIEW);
        let mut is_sung = |offset, position| {
            (test.app.cfg.lyric_offset_ms, test.app.position) = (offset, position);
            inks(&frames(&mut test, 100), "Beta")[0].1 == look().accent
        };
        assert_eq!([is_sung(0, 98.99), is_sung(0, 99.01)], [false, true]);
        assert_eq!([is_sung(500, 98.49), is_sung(500, 98.51)], [false, true]);
    }

    #[test]
    fn what_was_heard_is_drawn_and_the_rest_is_a_line() {
        let mut test = on(Some(Level::Song), VIEW);
        test.app.envelopes.put(2, 0.0, &[200; 5000]);
        let drawn = test.frame(vec![]);
        let y = at(&test, 0.0).y;
        let heights = |from: f64, to: f64| -> Vec<f32> {
            let (from, to) = (at(&test, from).x, at(&test, to).x);
            // the band and the playhead are higher
            let bars = strips(&drawn).into_iter().map(|(rect, _)| rect).filter(|rect| rect.height() < 240.0);
            bars.filter(|bar| bar.left() >= from && bar.right() <= to && (bar.center().y - y).abs() < 0.6).map(|bar| bar.height()).collect()
        };
        let heard = heights(1.0, 49.0);
        assert!(heard.len() > 60 && heard.iter().all(|height| *height > 100.0), "{heard:?}");
        let rest = heights(51.0, 200.0);
        assert!(!rest.is_empty() && rest.iter().all(|height| (*height - 1.5).abs() < 1e-3), "{rest:?}");
        test.app.stage.view.wish(Wish::Level(Level::Queue));
        let drawn = frames(&mut test, 400);
        let thin = strips(&drawn).into_iter().filter(|(rect, _)| (rect.height() - 1.5).abs() < 1e-3).count();
        assert_eq!(thin, 0, "only the bands are there");
    }

    #[test]
    fn a_whole_waveform_grows_out_of_what_was_heard_and_comes_to_rest() {
        let mut test = on(Some(Level::Song), VIEW);
        test.app.envelopes.put(2, 0.0, &[value(0.05); 2000]);
        frames(&mut test, 5);
        let y = at(&test, 0.0).y;
        // the line ahead is one strip, so a bar is found by its place and not by its number
        let heights = |drawn: &Drawn| -> Vec<(i32, f32)> {
            let bars = strips(drawn).into_iter().map(|(rect, _)| rect).filter(|rect| rect.height() < 240.0 && rect.width() < 4.0 && (rect.center().y - y).abs() < 0.6);
            bars.map(|bar| (bar.left().round() as i32, bar.height())).collect()
        };
        let height = |heights: &[(i32, f32)], x: i32| heights.iter().find(|(left, _)| *left == x).map_or(1.5, |(_, height)| *height);
        let half = test.window.y * HALF.start();

        let mut last = heights(&test.frame(vec![]));
        let first = last.clone();
        let values = (0..20_000).map(|n| value(if n % 2000 < 1000 { 0.05 } else { 0.7 })).collect();
        test.app.envelopes.set_whole(2, Envelope::whole(values).unwrap());
        let mut count = 0;
        loop {
            let drawn = test.frame(vec![]);
            let now = heights(&drawn);
            for (x, new) in &now {
                let old = height(&last, *x);
                assert!((new - old).abs() < 0.16 * half, "frame {count}: {old} to {new} at {x}");
            }
            last = now;
            count += 1;
            if drawn.repaint >= Duration::from_millis(400) {
                break;
            }
            assert!(count < 240, "it never comes to rest");
        }
        assert!(count > 30, "{count}");
        let tallest = |heights: &[(i32, f32)]| heights.iter().map(|(_, height)| *height).fold(0.0, f32::max);
        assert!(tallest(&last) > 1.4 * half && tallest(&first) < half, "{} to {}", tallest(&first), tallest(&last));
        assert!(!test.app.envelopes.get(2).unwrap().has_before());
        assert_eq!(heights(&test.frame(vec![])), last);
    }

    /// A minute on the song level with Calm, each frame when it was asked for, and a second of a quiet song heard in
    /// each second: how many frames, and the greatest change of the highest bar in one of them.
    fn calm_minute(is_known: bool) -> (usize, f32) {
        let mut test = on(Some(Level::Song), ALONE);
        (test.app.cfg.motion, test.app.playing) = (Motion::Calm, true);
        if is_known {
            test.app.envelopes.set_whole(2, Envelope::whole(vec![value(0.02); 20_000]).unwrap());
        } else {
            test.app.envelopes.put(2, 20.0, &[value(0.02); 100]);
        }
        frames(&mut test, 400);
        let y = at(&test, 0.0).y;
        let (mut heard, mut count, mut last, mut most) = (21, 0, None, 0.0_f32);
        let mut time = 0.0;
        while time < 60.0 {
            if time > f64::from(heard - 20) {
                test.app.envelopes.put(2, f64::from(heard), &[value(0.02); 100]);
                heard += 1;
            }
            let drawn = test.frame(vec![]);
            let bars = strips(&drawn).into_iter().map(|(rect, _)| rect).filter(|rect| rect.height() < 240.0 && rect.width() < 4.0 && (rect.center().y - y).abs() < 0.6);
            let highest = bars.map(|bar| bar.height()).fold(0.0, f32::max);
            most = most.max(last.replace(highest).map_or(0.0, |last: f32| (last - highest).abs()));
            count += 1;
            test.step = drawn.repaint.as_secs_f64().max(1.0 / 60.0);
            time += test.step;
        }
        (count, most)
    }

    #[test]
    fn a_song_that_is_only_heard_asks_for_no_more_frames_with_calm() {
        let ((known, _), (heard, step)) = (calm_minute(true), calm_minute(false));
        assert!((200..500).contains(&known) && heard <= known, "{heard} instead of {known}");
        assert!((0.1..4.0).contains(&step), "{step}");
    }

    /// What was heard of the second song becomes the whole of it, and the glide has begun.
    fn gliding(test: &mut TestApp) {
        test.app.envelopes.put(2, 0.0, &[value(0.05); 2000]);
        frames(test, 5);
        test.app.envelopes.set_whole(2, Envelope::whole(vec![value(0.7); 20_000]).unwrap());
        frames(test, 5);
        assert!(has_before(test));
    }

    fn has_before(test: &mut TestApp) -> bool {
        test.app.envelopes.get(2).expect("the song").has_before()
    }

    #[test]
    fn a_glide_ends_with_the_view() {
        let mut test = on(Some(Level::Song), VIEW);
        gliding(&mut test);
        test.app.now_open = false;
        frames(&mut test, 3);
        assert!(!has_before(&mut test) && test.app.stage.waves.is_empty(), "closed");

        let mut test = on(Some(Level::Song), VIEW);
        gliding(&mut test);
        test.app.detach();
        assert!(!has_before(&mut test), "the window is gone");

        // the song is current no more, and far from what the level shows
        let mut test = on(Some(Level::Lyrics), VIEW);
        gliding(&mut test);
        (test.app.queue_index, test.app.current, test.app.position) = (3, Some(song(4)), 100.0);
        let left = (0..60).position(|_| {
            test.frame(vec![]);
            !test.app.stage.waves.contains_key(&2)
        });
        assert!(left.is_some_and(|frame| frame < 40) && !has_before(&mut test), "out of view: {left:?}");
    }

    #[test]
    fn a_song_that_is_twice_in_the_queue_glides_once() {
        let [once, twice] = [3, 2].map(|next| {
            let mut test = on(Some(Level::Queue), VIEW);
            test.app.queue[2] = song(next);
            gliding(&mut test);
            let glide: Vec<Wave> = (0..200).map(|_| { test.frame(vec![]); test.app.stage.waves[&2].0 }).collect();
            assert!(!has_before(&mut test));
            glide
        });
        assert!(once[0] != once[199]);
        assert_eq!(once, twice);
    }

    #[test]
    fn the_wheel_zooms_and_does_not_scroll_anything_else() {
        let mut test = on(Some(Level::Song), VIEW);
        let place = at(&test, 100.0);
        test.frame(vec![Event::PointerMoved(place)]);
        let mut wheel = |delta: Vec2, modifiers: Modifiers| {
            test.app.stage.view.wish(Wish::Level(Level::Song));
            frames(&mut test, 200);
            let before = test.app.stage.view.points_per_second();
            test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Line, delta, modifiers }]);
            assert_eq!(test.ctx.input(|input| input.smooth_scroll_delta), Vec2::ZERO);
            frames(&mut test, 200);
            (test.app.stage.view.points_per_second() / before).ln()
        };
        let out = wheel(vec2(0.0, -1.0), Modifiers::NONE);
        assert!((out + 0.35).abs() < 0.01, "a notch down zooms out, {out}");
        let closer = wheel(vec2(0.0, 1.0), Modifiers::NONE);
        assert!((closer - 0.35).abs() < 0.01, "{closer}");
        assert_eq!(wheel(vec2(0.0, -1.0), Modifiers::SHIFT), 0.0);
        assert_eq!(wheel(vec2(-2.0, -1.0), Modifiers::NONE), 0.0);
    }

    #[test]
    fn a_song_that_ended_leaves_the_playhead_at_its_end() {
        let mut test = on(Some(Level::Song), VIEW);
        (test.app.position, test.app.playing) = (199.7, true);
        test.frame(vec![]);
        test.app.stop_at_end();
        frames(&mut test, 300);
        assert_eq!(scene(&test).now.time, 200.0);
        let before = (playhead(&test), at(&test, 200.0));
        let drawn = frames(&mut test, 100);
        assert_eq!((playhead(&test), at(&test, 200.0)), before);
        assert!(drawn.repaint > Duration::from_millis(400), "{:?}", drawn.repaint);
        assert!((before.0 - before.1.x).abs() < 0.01);
    }

    /// The queue level in a jam of four songs that is at the second one.
    fn jamming() -> (TestApp, impl FnMut() -> Vec<Op>) {
        let (mut test, mut ops) = in_jam(4);
        test.pick(read(&format!("format = 2\nname = \"Test\"\n[detail]\n{VIEW}")).unwrap());
        (test.app.now_open, test.app.playing, test.step) = (true, false, 1.0 / 60.0);
        test.frame(vec![]);
        test.app.stage.view.wish(Wish::Level(Level::Queue));
        frames(&mut test, 400);
        ops();
        (test, ops)
    }

    #[test]
    fn a_room_that_is_ahead_plays_what_was_clicked() {
        let (mut test, mut ops) = jamming();
        (test.app.current, test.app.position) = (Some(song(1)), 190.0);
        frames(&mut test, 400);
        ops();
        let (heard, next) = (at(&test, 50.0), at(&test, 250.0));
        test.click(heard);
        let asked = ops();
        let [Op::PlayEntry { entry, pos, play: true }] = &asked[..] else { panic!("{asked:?}") };
        assert!(entry.1 == 1 && (pos - 50.0).abs() < 1.0, "{asked:?}");
        test.click(next);
        let asked = ops();
        let [Op::Seek { expect, pos, .. }] = &asked[..] else { panic!("{asked:?}") };
        assert!(expect.1 == 2 && (pos - 50.0).abs() < 1.0, "{asked:?}");
        assert_eq!(test.app.position, 190.0, "the first song is still heard");
    }

    #[test]
    fn seeking_goes_to_the_room_in_a_jam() {
        let (mut test, mut ops) = jamming();
        let (own, next) = (at(&test, 50.0), at(&test, 250.0));
        test.click(next);
        let asked = ops();
        let [Op::PlayEntry { entry, pos, play: true }] = &asked[..] else { panic!("{asked:?}") };
        assert!(entry.1 == 3 && (pos - 50.0).abs() < 1.0, "{asked:?}");
        test.click(own);
        let asked = ops();
        let [Op::Seek { pos, .. }] = &asked[..] else { panic!("{asked:?}") };
        assert!((pos - 50.0).abs() < 1.0, "{asked:?}");
    }

    #[test]
    fn the_text_size_changes_only_with_song_lyrics_or_height() {
        let mut test = on(Some(Level::Lyrics), VIEW);
        let sizes = |test: &mut TestApp| {
            let mut sizes = std::collections::BTreeSet::new();
            for frame in 0..300 {
                test.app.position = 95.0 + f64::from(frame) / 60.0;
                let drawn = test.frame(vec![]);
                sizes.extend(["Alpha", "Beta", "Gamma"].iter().flat_map(|line| inks(&drawn, line)).map(|(size, _)| size as i32));
            }
            sizes.into_iter().collect::<Vec<_>>()
        };
        assert_eq!(sizes(&mut test), [72]);
        test.window.y = 300.0;
        frames(&mut test, 2);
        assert_eq!(sizes(&mut test), [24]);
    }

    #[test]
    fn the_queue_starts_as_far_from_the_window_with_any_padding() {
        // The padding left and right, and where the nine songs start and end in a window 1440 wide.
        for (left, right, starts, ends) in [("0", "0", 46.08, 1393.92), ("20", "0", 46.08, 1393.92), ("3.2vw", "3.2vw", 46.08, 1393.92), ("100", "60", 46.08, 1393.92)] {
            let view = VIEW.replacen("padding = 0", &format!("padding = [0, \"{right}\", 0, \"{left}\"]").replace("\"0\"", "0"), 1);
            let mut test = on(Some(Level::Queue), &view);
            test.app.queue = (1..=12).map(song).collect();
            frames(&mut test, 400);
            let reach = |away| scene(&test).reach(&test.app.stage.view, scene(&test).span(away).unwrap());
            let row = (reach(-1).min, reach(7).max);
            assert!((row.0 - starts).abs() < 1.0 && (row.1 - ends).abs() < 1.0, "{left}, {right}: {row:?}");
        }
    }

    #[test]
    fn the_songs_reach_the_window_through_padding_only() {
        let padded = VIEW.replacen("padding = 0", "padding = 40", 1);
        let own = format!("{padded}[detail.timeline]\npadding = [0, 10]\n");
        let group = |style: &str| format!("{}[detail.box]\ncolumns = [\"1fr\"]\nrows = [\"1fr\"]\nlayout = \"timeline\"\npadding = [0, 12]\n{style}", padded.replacen("\ntimeline\n", "\nbox\n", 1));
        let beside = |columns: &str, row: &str| {
            let text = padded.replacen("columns = [\"1fr\"]", &format!("columns = {columns}\ncolumn_gap = 0"), 1);
            text.replacen("levels\nrelief\ntimeline\ntabs", &format!("levels levels\nrelief relief\n{row}\ntabs tabs"), 1)
        };
        // What it says about the padding, and from where to where the timeline draws.
        let cases = [
            ("only padding", padded.clone(), 0.0, 1440.0),
            ("padding of its own", own, 0.0, 1440.0),
            ("in a group", group(""), 0.0, 1440.0),
            ("in a card", group("background = \"panel\"\n"), 52.0, 1388.0),
            ("a card itself", format!("{padded}[detail.timeline]\nbackground = \"panel\"\n"), 40.0, 1400.0),
            ("with a neighbour at its left", beside("[\"100\", \"1fr\"]", "artist timeline"), 140.0, 1440.0),
            ("with a neighbour at its right", beside("[\"1fr\", \"100\"]", "timeline artist"), 0.0, 1300.0),
            ("beside an empty cell", beside("[\"100\", \"1fr\"]", ". timeline"), 140.0, 1440.0),
        ];
        for (name, view, from, to) in cases {
            let mut test = on(Some(Level::Song), &view);
            let x = scene(&test).area.x_range();
            assert!((x.min - from).abs() < 0.01 && (x.max - to).abs() < 0.01, "{name}: {x:?}");
            let playhead = scene(&test).playhead(&test.app.stage.view);
            assert!(from > 0.0 || to < 1440.0 || (playhead - 0.34 * 1440.0).abs() < 0.01, "{name}: {playhead}");
            // a click counts where it is drawn, and only there
            let y = scene(&test).area.center().y;
            let is_taken = |test: &mut TestApp, x: f32| {
                let before = test.app.stage.view.shown(&scene(test).now);
                test.click(pos2(x, y));
                let is_taken = test.app.stage.view.shown(&scene(test).now) != before || test.app.position != 100.0;
                test.app.position = 100.0;
                is_taken
            };
            assert!(is_taken(&mut test, from + 3.0), "{name}: a click at its left end");
            if from > 0.0 {
                let mut test = on(Some(Level::Song), &view);
                // egui gives a click up to 5 points beside something to it
                assert!(!is_taken(&mut test, from - 8.0), "{name}: a click beside it");
            }
        }
    }

    #[test]
    fn the_titles_of_the_queue_stay_above_the_buttons() {
        for window in [vec2(480.0, 300.0), vec2(640.0, 300.0), vec2(640.0, 400.0), vec2(700.0, 500.0), vec2(899.0, 600.0), vec2(900.0, 600.0), vec2(1440.0, 900.0)] {
            let mut test = flood(window);
            test.app.now_open = true;
            test.step = 1.0 / 60.0;
            test.app.queue[2] = crate::model::Track { title: "Gyp".into(), duration: 600, ..song(3) };
            test.frame(vec![]);
            test.app.stage.view.wish(Wish::Level(Level::Queue));
            let drawn = frames(&mut test, 400);
            let buttons = drawn.texts(icons::PLAY).into_iter().chain(drawn.texts(icons::QUEUE)).map(|icon| icon.top()).fold(f32::MAX, f32::min);
            let titles: Vec<Rect> = drawn.texts("Gyp").into_iter().filter(|text| text.top() > scene(&test).area.center().y).collect();
            assert_eq!(titles.len(), 1, "{window:?}");
            assert!(titles.iter().all(|title| title.bottom() + 4.0 < buttons), "{window:?}: {titles:?} and buttons from {buttons}");
        }
    }

    #[test]
    fn the_playhead_ends_above_the_titles_of_the_queue() {
        for (level, below) in [(Level::Song, 12.0), (Level::Queue, 0.0)] {
            let mut test = on(Some(level), VIEW);
            let drawn = frames(&mut test, 2);
            let (area, x) = (scene(&test).area, scene(&test).playhead(&test.app.stage.view));
            let ends = drawn.shapes.iter().filter_map(|clipped| if let Shape::Mesh(mesh) = &clipped.shape { Some(mesh.calc_bounds()) } else { None });
            let line = ends.filter(|rect| rect.width() < 6.0 && (rect.center().x - x).abs() < 1.0).map(|rect| rect.bottom()).fold(0.0, f32::max);
            let far = if level == Level::Queue { 1.0 } else { 0.0 };
            let band = area.center().y + (test.window.y * lerp(HALF, far)).min(area.height() / 2.0);
            assert!((line - band - below).abs() < 1.5, "{level:?}: the line ends at {line}, the band at {band}");
        }
    }

    #[test]
    fn the_covers_stand_over_their_songs_on_the_queue_level() {
        let test = on(Some(Level::Queue), VIEW);
        let mut drawn: Vec<(u64, f32)> = test.app.stage.drawn.iter().map(|(id, cover)| (*id, cover.center.x)).collect();
        drawn.sort_by_key(|(id, _)| *id);
        assert_eq!(drawn.len(), 4);
        for (id, x) in drawn {
            let span = scene(&test).axis.spans.iter().find(|span| span.id == id).unwrap();
            let reach = scene(&test).reach(&test.app.stage.view, span);
            assert!((x - reach.center()).abs() < 1.0, "song {id}: {x} in {reach:?}");
        }
    }

    #[test]
    fn a_light_cover_behind_a_text_does_not_hide_it() {
        let shades = |drawn: &Drawn| -> Vec<Rect> {
            let rects = drawn.shapes.iter().filter_map(|clipped| if let Shape::Rect(shape) = &clipped.shape { Some(shape) } else { None });
            let ground = crate::theme::look().background;
            rects.filter(|shape| shape.fill == ground.gamma_multiply(SHADE)).map(|shape| shape.rect).collect()
        };
        for level in [Level::Queue, Level::Song, Level::Lyrics] {
            let mut test = on(Some(level), VIEW);
            let drawn = test.frame(vec![]);
            let time = drawn.shapes.iter().find_map(|clipped| match &clipped.shape {
                Shape::Text(shape) if shape.galley.text() == "1:40" => Some(shape.visual_bounding_rect()),
                _ => None,
            });
            let time = time.expect("there is no time at the playhead");
            assert!(shades(&drawn).iter().any(|shade| shade.contains_rect(time)), "{level:?}: {time:?} in {:?}", shades(&drawn));
            let area = scene(&test).area;
            let behind_lyrics = shades(&drawn).iter().any(|shade| shade.width() >= area.width());
            assert_eq!(behind_lyrics, level == Level::Lyrics, "{level:?}");
            assert_eq!(shades(&on(Some(level), ALONE).frame(vec![])), [], "{level:?}, without a relief");
        }
    }

    #[test]
    fn songs_have_their_titles_on_the_queue_level_only() {
        let mut test = on(Some(Level::Queue), VIEW);
        let titles = |drawn: &Drawn| (1..=4).filter(|id| drawn.contains(&format!("Song {id}"))).count();
        assert_eq!(titles(&test.frame(vec![])), 4);
        test.app.stage.view.wish(Wish::Level(Level::Song));
        assert_eq!(titles(&frames(&mut test, 400)), 0);
    }

    #[test]
    fn a_calm_timeline_draws_when_it_has_moved_a_pixel() {
        let mut test = on(Some(Level::Song), ALONE);
        (test.app.cfg.motion, test.app.playing) = (Motion::Calm, true);
        let mut repaint = |level| {
            test.app.stage.view.wish(Wish::Level(level));
            frames(&mut test, 400);
            (0..5).map(|_| test.frame(vec![]).repaint).max().unwrap().as_secs_f32()
        };
        let [queue, song, lyrics] = [Level::Queue, Level::Song, Level::Lyrics].map(&mut repaint);
        assert!((queue - 0.25).abs() < 0.002, "{queue}");
        assert!((song - 1.0 / 5.76).abs() < 0.002, "{song}");
        assert!(lyrics < 0.02, "{lyrics}");
        test.app.playing = false;
        assert!(frames(&mut test, 400).repaint > Duration::from_millis(400));
    }

    #[test]
    fn what_the_network_says_cannot_break_the_timeline() {
        let endless = "la ".repeat(40_000);
        let odd: Vec<Lyrics> = vec![
            timed(&[(0.0, &endless), (0.0, ""), (0.0, "x"), (1e300, "y"), (f64::NAN, "z")]),
            Lyrics { word_times: vec![vec![(5.0, 5.0); 40_000]], plain: String::new(), synced: vec![(5.0, endless.clone())] },
            timed(&[(3.0, ""), (4.0, "")]),
            Lyrics { word_times: vec![vec![(99.0, 1e9)]], plain: String::new(), synced: vec![(99.0, "one".into())] },
        ];
        for lyrics in odd {
            for (length, count) in [(0, 1), (1, 4000), (u32::MAX, 3)] {
                let mut test = detailed(VIEW);
                test.app.queue = (1..=count).map(|id| crate::model::Track { duration: length, title: endless.clone(), ..song(id) }).collect();
                (test.app.queue_index, test.app.current) = (0, Some(song(1)));
                test.app.duration = f64::from(length);
                test.frame(vec![]);
                answer(&mut test, 1, lyrics.clone());
                for level in [Level::Lyrics, Level::Queue] {
                    test.app.stage.view.wish(Wish::Level(level));
                    let drawn = frames(&mut test, 30);
                    assert!(strips(&drawn).iter().all(|(rect, _)| rect.is_finite()));
                }
                let place = at(&test, 0.5);
                test.click(place);
                assert!(test.app.position.is_finite());
            }
        }
    }

    /// 120 beats a minute, loud until 10 s before its end. It goes over into another such song 26 s before its end.
    fn beaten() -> Beats {
        Beats { seconds: 200.0, sound_from: 0.02, loud_from: 0.02, loud_to: 190.02, grid: Some(Grid { beat: 0.5, first: 0.02, head: 3.0, tail: 3.0 }) }
    }

    /// 4 % slower, and silent for 10 s at its start.
    fn slower() -> Beats {
        Beats { sound_from: 10.0, loud_from: 10.0, loud_to: 189.3, grid: Some(Grid { beat: 0.52, first: 0.02, head: 3.0, tail: 3.0 }), ..beaten() }
    }

    /// Paused at 100 of 200 s in song 2 with Mix, at rest on the song level. Songs 2 and 3 have their waveforms and
    /// these shapes, and the engine does not have song 3 yet.
    fn before_a_mix(next: Option<Beats>) -> (TestApp, Receiver<AudioCmd>, Sender<AudioEv>) {
        let mut test = on(Some(Level::Song), VIEW);
        let (asked, said) = listen(&mut test);
        test.app.cfg.set_transition(TransitionMode::Mix);
        for (id, beats) in [(2, Some(beaten())), (3, next)] {
            test.app.envelopes.set_whole(id, Envelope::whole(vec![value(0.3); 20_000]).unwrap());
            test.app.mixing.shape_arrived(id, beats);
        }
        frames(&mut test, 2);
        // a choice that waits for lyrics is not told anew
        for track_id in [2, 3] {
            test.events.send(Ev::Lyrics { track_id, lyrics: None }).unwrap();
        }
        frames(&mut test, 400);
        (test, asked, said)
    }

    fn stream_of_the_next(test: &mut TestApp) {
        test.app.stream_ready(3, StreamInfo::default(), true);
        frames(test, 2);
    }

    /// What the engine was told about how the next song follows.
    fn follows(asked: &Receiver<AudioCmd>) -> Vec<Follow> {
        let follow = |cmd| match cmd {
            AudioCmd::Preload { follow, .. } | AudioCmd::Refollow { follow, .. } => Some(follow),
            _ => None,
        };
        asked.try_iter().filter_map(follow).collect()
    }

    fn told(asked: &Receiver<AudioCmd>) -> Follow {
        follows(asked).pop().expect("the engine was told nothing")
    }

    fn mix_of(asked: &Receiver<AudioCmd>) -> Mix {
        let follow = told(asked);
        let Follow::Mix(mix) = follow else { panic!("{follow:?}") };
        mix
    }

    fn with_a_mix(next: Beats) -> (TestApp, Receiver<AudioCmd>, Sender<AudioEv>, Mix) {
        let (mut test, asked, said) = before_a_mix(Some(next));
        stream_of_the_next(&mut test);
        let mix = mix_of(&asked);
        (test, asked, said, mix)
    }

    /// Where a second of a song of the axis is.
    fn x_in(test: &TestApp, id: u64, seconds: f64) -> f32 {
        let span = scene(test).axis.spans.iter().find(|span| span.id == id).expect("the song is not on the axis");
        at(test, span.start + seconds).x
    }

    /// The alphas of what is drawn of the waveform of a song between two of its seconds.
    fn alphas(test: &TestApp, drawn: &Drawn, id: u64, from: f64, to: f64) -> Vec<u8> {
        let (y, range) = (at(test, 0.0).y, x_in(test, id, from)..x_in(test, id, to));
        let waveform = strips(drawn).into_iter().filter(|(rect, _)| rect.height() < 240.0 && (rect.center().y - y).abs() < 0.6);
        waveform.filter(|(rect, _)| range.contains(&rect.center().x)).map(|(_, color)| color.a()).collect()
    }

    /// The strips of 2 points, from where to where.
    fn lines(drawn: &Drawn) -> Vec<(Rect, Color32)> {
        strips(drawn).into_iter().filter(|(rect, _)| (rect.height() - 2.0).abs() < 1e-3).collect()
    }

    fn is_at_a_half(dim: &[u8], heard: &[u8]) -> bool {
        let half = |alpha: &u8| f32::from(*alpha) / 2.0;
        !dim.is_empty() && !heard.is_empty() && dim.iter().all(|dim| heard.iter().all(|heard| (f32::from(*dim) - half(heard)).abs() <= 1.0))
    }

    fn is_even(alphas: &[u8]) -> bool {
        !alphas.is_empty() && alphas.iter().all(|alpha| *alpha == alphas[0])
    }

    /// Whether the current song and the next one are drawn as without a transition.
    fn is_unmarked(test: &TestApp, drawn: &Drawn) -> bool {
        lines(drawn).is_empty() && is_even(&alphas(test, drawn, 2, 101.0, 200.0)) && is_even(&alphas(test, drawn, 3, 0.0, 60.0))
    }

    fn assert_the_overlap_is_underlined(test: &TestApp, drawn: &Drawn, mix: &Mix) {
        let lines = lines(drawn);
        let expected = [(2, mix.leave, mix.length), (3, mix.enter, mix.tempo.passed(mix.length))];
        assert_eq!(lines.len(), 2, "{lines:?}");
        for ((rect, color), (id, from, length)) in lines.iter().zip(expected) {
            let [left, right] = [from, from + length].map(|seconds| x_in(test, id, seconds));
            assert!((rect.left() - left).abs() < 0.5 && (rect.right() - right).abs() < 0.5, "song {id}: {rect:?}, not {left} to {right}");
            assert_eq!(*color, Inks::new().sung);
            // under the waveform, at the band
            let half = test.window.y * HALF.start();
            assert!((rect.top() - (at(test, 0.0).y + half - 2.0)).abs() < 1.0, "{rect:?}");
        }
    }

    #[test]
    fn a_mix_dims_what_is_left_out_and_underlines_the_overlap() {
        for has_waveform in [true, false] {
            let (mut test, _asked, _said, mix) = with_a_mix(slower());
            assert!(mix.enter > 5.0 && mix.tempo.speed > 1.03 && mix.length > 10.0, "{mix:?}");
            if !has_waveform {
                test.app.envelopes = crate::envelope::Store::default();
                test.app.stage.waves.clear();
            }
            let drawn = frames(&mut test, 400);
            let end = mix.leave + mix.length;
            let heard = alphas(&test, &drawn, 2, 101.0, end);
            assert!(is_at_a_half(&alphas(&test, &drawn, 2, end, 200.0), &heard), "{has_waveform}: {heard:?}");
            let heard = alphas(&test, &drawn, 3, mix.enter, 60.0);
            let before = alphas(&test, &drawn, 3, 0.0, mix.enter);
            assert!(is_at_a_half(&before, &heard), "{has_waveform}: {before:?} and {heard:?}");
            assert_the_overlap_is_underlined(&test, &drawn, &mix);
            assert!(drawn.repaint > Duration::from_millis(400), "{has_waveform}: {:?}", drawn.repaint);
        }
    }

    #[test]
    fn an_echo_leaves_parts_out_and_has_no_line() {
        let (mut test, _asked, _said, mix) = with_a_mix(Beats { grid: None, ..slower() });
        assert_eq!((mix.kind, mix.length), (Kind::Echo, 0.0), "{mix:?}");
        assert!(mix.enter > 5.0 && mix.leave < 195.0, "{mix:?}");
        let drawn = test.frame(vec![]);
        assert_eq!(lines(&drawn), []);
        assert!(is_at_a_half(&alphas(&test, &drawn, 2, mix.leave, 200.0), &alphas(&test, &drawn, 2, 101.0, mix.leave)));
        assert!(is_at_a_half(&alphas(&test, &drawn, 3, 0.0, mix.enter), &alphas(&test, &drawn, 3, mix.enter, 60.0)));
    }

    #[test]
    fn another_mix_moves_the_marks_and_the_takeover_ends_them() {
        let (mut test, asked, said, first) = with_a_mix(slower());
        test.app.mixing.shape_arrived(2, Some(Beats { loud_to: 182.02, ..beaten() }));
        let drawn = frames(&mut test, 400);
        let mix = mix_of(&asked);
        assert!((first.leave - mix.leave - 8.0).abs() < 0.1, "{first:?} {mix:?}");
        assert_the_overlap_is_underlined(&test, &drawn, &mix);
        let end = mix.leave + mix.length;
        assert!(is_at_a_half(&alphas(&test, &drawn, 2, end, 200.0), &alphas(&test, &drawn, 2, 101.0, end)));

        // the new song is heard and the old one is still the current one
        test.app.position = mix.leave + 3.0;
        said.send(AudioEv::Entered { track_id: 3 }).unwrap();
        let drawn = frames(&mut test, 400);
        assert_eq!(lines(&drawn).len(), 2);

        let mut event = started(3);
        if let AudioEv::Started { start, .. } = &mut event {
            *start = mix.enter + mix.tempo.passed(mix.length / 2.0);
        }
        said.send(event).unwrap();
        let drawn = frames(&mut test, 400);
        assert_eq!(scene(&test).axis.spans[scene(&test).axis.current].id, 3);
        assert_eq!(lines(&drawn), []);
        for (id, from, to) in [(2, 0.0, 200.0), (3, 40.0, 60.0)] {
            assert!(is_even(&alphas(&test, &drawn, id, from, to)), "song {id}: {:?}", alphas(&test, &drawn, id, from, to));
        }
        let start = test.app.position;
        assert_eq!(alphas(&test, &drawn, 3, 0.0, mix.enter).first(), alphas(&test, &drawn, 3, mix.enter, start).first());
    }

    #[test]
    fn a_mix_for_a_song_that_is_not_the_next_one_any_more_leaves_no_mark() {
        let (mut test, _asked, _said, _) = with_a_mix(slower());
        test.app.queue.swap(2, 3);
        test.app.envelopes.set_whole(4, Envelope::whole(vec![value(0.3); 20_000]).unwrap());
        let drawn = frames(&mut test, 400);
        assert_eq!(test.app.preload.map(|(_, _, id)| id), Some(4));
        assert_eq!(lines(&drawn), []);
        assert!(is_even(&alphas(&test, &drawn, 2, 101.0, 200.0)) && is_even(&alphas(&test, &drawn, 4, 0.0, 60.0)));
    }

    #[test]
    fn a_song_without_a_length_is_not_marked() {
        let (mut test, _asked, _said, mix) = with_a_mix(slower());
        test.app.queue[2].duration = 0;
        let drawn = frames(&mut test, 400);
        assert_eq!(lines(&drawn).len(), 1, "of the current song only");
        assert!((lines(&drawn)[0].0.left() - x_in(&test, 2, mix.leave)).abs() < 0.5);
        assert!(is_even(&alphas(&test, &drawn, 3, 0.0, 60.0)));

        let (mut test, _asked, _said, mix) = with_a_mix(slower());
        test.app.duration = 0.0;
        let drawn = frames(&mut test, 400);
        assert_eq!(lines(&drawn).len(), 1, "of the next song only");
        assert!((lines(&drawn)[0].0.left() - x_in(&test, 3, mix.enter)).abs() < 0.5);
    }

    /// The engine drops a mix that a seek goes to or past, and says nothing about it.
    #[test]
    fn a_mix_that_was_skipped_by_a_seek_leaves_no_mark() {
        // where the seeks go, from the place of the mix, and whether it is marked after them
        let orders: [(&[f64], bool); 4] = [(&[5.0, -5.0], false), (&[-0.5], false), (&[-5.0], true), (&[5.0, -30.0], true)];
        for (seeks, is_marked) in orders {
            let (mut test, _asked, _said, mix) = with_a_mix(slower());
            for seconds_after in seeks {
                test.app.seek(mix.leave + seconds_after);
                frames(&mut test, 400);
            }
            let drawn = test.frame(vec![]);
            assert_eq!(lines(&drawn).len(), if is_marked { 2 } else { 0 }, "{seeks:?}");
        }

        let (mut test, _asked, said, mix) = with_a_mix(slower());
        test.app.seek(mix.leave - 5.0);
        test.app.position = mix.leave + 3.0;
        assert_eq!(lines(&frames(&mut test, 400)), [], "its place is long gone and the new song does not sound");
        // it has begun all the same
        said.send(AudioEv::Entered { track_id: 3 }).unwrap();
        assert_eq!(lines(&frames(&mut test, 400)).len(), 2);
    }

    #[test]
    fn a_seek_far_enough_back_tells_the_same_mix_again() {
        for has_begun in [false, true] {
            let (mut test, asked, said, mix) = with_a_mix(slower());
            if has_begun {
                test.app.position = mix.leave + 3.0;
                said.send(AudioEv::Entered { track_id: 3 }).unwrap();
                frames(&mut test, 2);
                assert!(test.app.is_entering());
            } else {
                test.app.seek(mix.leave + 5.0);
                frames(&mut test, 2);
            }
            test.app.seek(mix.leave - 5.0);
            assert_eq!(lines(&frames(&mut test, 400)), [], "{has_begun}: too late to be told again");
            assert_eq!(follows(&asked), [], "{has_begun}");

            test.app.seek(mix.leave - 30.0);
            let drawn = frames(&mut test, 400);
            assert_eq!(follows(&asked), [Follow::Mix(mix)], "{has_begun}");
            assert_the_overlap_is_underlined(&test, &drawn, &mix);
        }
    }

    #[test]
    fn a_next_song_that_was_taken_back_is_not_marked_before_the_engine_has_it_again() {
        for is_taken_over in [false, true] {
            let (mut test, _asked, _said, _) = with_a_mix(slower());
            if is_taken_over {
                test.app.taken_over(None);
                test.app.is_elsewhere = false;
            } else {
                test.app.queue.remove(2);
                frames(&mut test, 2);
                test.app.queue.insert(2, song(3));
            }
            let drawn = frames(&mut test, 400);
            assert_eq!(test.app.preload.map(|(_, _, id)| id), Some(3), "{is_taken_over}");
            assert_eq!(lines(&drawn), [], "{is_taken_over}");
            assert!(is_unmarked(&test, &drawn), "{is_taken_over}");

            stream_of_the_next(&mut test);
            assert_eq!(lines(&frames(&mut test, 400)).len(), 2, "{is_taken_over}");
        }

        // the mixer had begun with it before it heard that it was taken back
        let (mut test, _asked, said, mix) = with_a_mix(slower());
        test.app.queue.remove(2);
        frames(&mut test, 2);
        test.app.position = mix.leave + 3.0;
        said.send(AudioEv::Entered { track_id: 3 }).unwrap();
        frames(&mut test, 2);
        assert!(test.app.is_entering());
    }

    #[test]
    fn a_second_song_like_the_next_one_is_not_marked() {
        let (mut test, _asked, _said, _) = with_a_mix(slower());
        test.app.queue[3] = song(3);
        test.app.stage.view.wish(Wish::Level(Level::Queue));
        let drawn = frames(&mut test, 400);
        assert_eq!(scene(&test).axis.spans.iter().filter(|span| span.id == 3).count(), 2);
        assert_eq!(lines(&drawn).len(), 2, "{:?}", lines(&drawn));
    }

    #[test]
    fn a_mix_stays_marked_until_the_engine_says_that_it_began() {
        let (mut test, _asked, _said, mix) = with_a_mix(slower());
        // the player's reports reach the place of the mix before the word that the new song sounds
        test.app.position = mix.leave + 3.0;
        assert_eq!(lines(&frames(&mut test, 400)).len(), 2);
    }

    #[test]
    fn another_setting_takes_the_marks_away() {
        let (mut test, _asked, _said, _) = with_a_mix(slower());
        test.app.cfg.set_transition(TransitionMode::Crossfade);
        let drawn = frames(&mut test, 400);
        assert!(is_unmarked(&test, &drawn));
    }

    #[test]
    fn without_a_mix_nothing_is_marked() {
        type Case = (&'static str, fn(&mut TestApp), Option<Beats>, Follow);
        let cases: [Case; 3] = [
            ("gapless", |test| test.app.position = 170.0, Some(slower()), Follow::Gapless),
            ("as set", |_| (), None, Follow::AsSet),
            ("Crossfade is set", |test| test.app.cfg.set_transition(TransitionMode::Crossfade), Some(slower()), Follow::AsSet),
        ];
        for (what, change, next, follow) in cases {
            let [(told_test, with), (_, without)] = [true, false].map(|is_told| {
                let (mut test, asked, _said) = before_a_mix(next);
                change(&mut test);
                frames(&mut test, 400);
                if is_told {
                    stream_of_the_next(&mut test);
                    assert_eq!(told(&asked), follow, "{what}");
                }
                let drawn = frames(&mut test, 400);
                (test, drawn)
            });
            assert!(lines(&with).is_empty() && is_even(&alphas(&told_test, &with, 3, 0.0, 60.0)), "{what}");
            assert_eq!(strips(&with), strips(&without), "{what}");
            assert_eq!(with.repaint, without.repaint, "{what}");
        }
        let (mut test, _asked, _said) = before_a_mix(Some(slower()));
        let drawn = test.frame(vec![]);
        assert!(is_unmarked(&test, &drawn), "the engine has nothing yet");
    }

    /// TIDAL's lines for the words of [`with_words`], from the fifth on, so that the column has other places for them.
    fn of_tidal(mark: &str) -> Lyrics {
        let synced = word_starts().into_iter().enumerate().skip(4).map(|(i, start)| (start, format!("Line{i}{mark}"))).collect();
        Lyrics { word_times: Vec::new(), plain: String::new(), synced }
    }

    /// Paused 10 s into the song with TIDAL's lines, everything at rest on this level.
    fn showing_tidal(level: Level) -> TestApp {
        let mut test = on(Some(level), VIEW);
        (test.app.cfg.word_lyrics, test.app.position) = (true, 10.0);
        answer(&mut test, 2, of_tidal(""));
        frames(&mut test, 400);
        test
    }

    fn lrclib_has_words(test: &mut TestApp) {
        test.app.words.answered(2, with_words(true));
        test.app.words.put_curve(2, curve());
    }

    fn tidal_answers_again(test: &mut TestApp) {
        test.events.send(Ev::Lyrics { track_id: 2, lyrics: Some(of_tidal("b")) }).unwrap();
    }

    /// The strongest lyrics that were painted: 1 for the sung ones at rest, 0 without any.
    fn text_opacity(drawn: &Drawn) -> f32 {
        let texts = drawn.shapes.iter().filter_map(|clipped| if let Shape::Text(shape) = &clipped.shape { Some(shape) } else { None });
        let lyrics = texts.filter(|shape| shape.galley.text().starts_with("Line") || shape.galley.text().starts_with("Word"));
        f32::from(lyrics.filter_map(|shape| shape.override_text_color).map(|color| color.a()).max().unwrap_or(0)) / 255.0
    }

    fn zoom(test: &TestApp) -> f32 {
        test.app.stage.view.points_per_second().ln()
    }

    #[test]
    fn the_text_goes_out_before_it_is_exchanged_and_comes_in_after() {
        type Trigger = (&'static str, fn(&mut TestApp));
        let triggers: [Trigger; 2] = [("LRCLIB's words", lrclib_has_words), ("a second answer from TIDAL", tidal_answers_again)];
        for (what, trigger) in triggers {
            for motion in [Motion::Full, Motion::Calm] {
                let mut test = showing_tidal(Level::Lyrics);
                test.app.cfg.motion = motion;
                let rest = frames(&mut test, 100);
                assert!(text_opacity(&rest) == 1.0 && rest.repaint > Duration::from_millis(100), "{what}");
                let (rev, first_zoom) = (test.app.lyrics_rev, zoom(&test));
                trigger(&mut test);
                let seen: Vec<(f32, bool, f32, Duration)> = (0..40)
                    .map(|_| {
                        let drawn = test.frame(vec![]);
                        (text_opacity(&drawn), test.app.lyrics_rev != rev, zoom(&test), drawn.repaint)
                    })
                    .collect();
                let exchanged = seen.iter().position(|(_, is_new, ..)| *is_new).expect("never exchanged");
                assert_eq!(seen[exchanged].0, 0.0, "{what}: exchanged while it can be seen, {seen:?}");
                let steps = seen.windows(2).map(|pair| (pair[1].0 - pair[0].0).abs());
                assert!(steps.chain([1.0 - seen[0].0]).all(|step| step <= 0.12), "{what}: {seen:?}");
                let is_back = |frame: &(f32, bool, f32, Duration)| frame.0 == 1.0;
                let back = exchanged + seen[exchanged..].iter().position(is_back).expect("it does not come back");
                assert!(back < 30 && seen[back..].iter().all(is_back), "{what}: {seen:?}");
                assert!(seen[1..back].iter().all(|frame| frame.3 < Duration::from_millis(20)), "{what}: {seen:?}");
                let after = frames(&mut test, 400);
                assert_eq!((after.repaint, test.app.stage.moves), (rest.repaint, false), "{what}");
                let way = (zoom(&test) - first_zoom).abs();
                assert!(what != "LRCLIB's words" || way > 0.1 && !test.app.lyrics.as_ref().unwrap().word_times.is_empty(), "{way}");
                let zooms: Vec<f32> = [first_zoom].into_iter().chain(seen.iter().map(|frame| frame.2)).collect();
                assert!(zooms.windows(2).all(|pair| (pair[1] - pair[0]).abs() <= 0.05 * way + 1e-4), "{what}: {zooms:?}");
            }
        }
    }

    #[test]
    fn the_column_keeps_its_place_over_an_exchange() {
        let mut test = showing_tidal(Level::Lyrics);
        test.app.open_drawer(crate::app::pieces::Drawer::Text);
        frames(&mut test, 400);
        let mut places = vec![test.app.drawer_lyrics.scroll()];
        lrclib_has_words(&mut test);
        for _ in 0..200 {
            test.frame(vec![]);
            places.push(test.app.drawer_lyrics.scroll());
        }
        assert!(places.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 42.0), "{places:?}");
        assert!((places[200] - places[0]).abs() > 100.0, "the sung line is elsewhere: {places:?}");
    }

    #[test]
    fn without_lyrics_on_the_timeline_they_are_exchanged_at_once() {
        let other_level = || showing_tidal(Level::Song);
        let closed_view = || {
            let mut test = showing_tidal(Level::Lyrics);
            test.app.now_open = false;
            frames(&mut test, 100);
            test
        };
        let no_timeline = || {
            let mut test = crate::app::pieces::tests::glass();
            test.app.now_open = true;
            test.frame(vec![]);
            answer(&mut test, 2, of_tidal(""));
            frames(&mut test, 100);
            test
        };
        let designs: [(&str, &dyn Fn() -> TestApp); 3] = [("the song level", &other_level), ("a closed view", &closed_view), ("Glass", &no_timeline)];
        for (what, design) in designs {
            let mut test = design();
            let rev = test.app.lyrics_rev;
            tidal_answers_again(&mut test);
            test.frame(vec![]);
            assert_eq!(test.app.lyrics_rev, rev + 1, "{what}");
        }
    }

    #[test]
    fn a_view_that_closes_during_the_fade_gets_the_new_lyrics_at_once() {
        let mut test = showing_tidal(Level::Lyrics);
        let rev = test.app.lyrics_rev;
        lrclib_has_words(&mut test);
        frames(&mut test, 4);
        assert_eq!(test.app.lyrics_rev, rev);
        test.app.now_open = false;
        frames(&mut test, 3);
        assert_eq!(test.app.lyrics_rev, rev + 1);
    }

    #[test]
    fn the_old_lyrics_come_back_without_an_exchange_if_they_are_wanted_again() {
        let mut test = showing_tidal(Level::Lyrics);
        let rev = test.app.lyrics_rev;
        lrclib_has_words(&mut test);
        let mut seen = vec![1.0];
        seen.extend((0..7).map(|_| text_opacity(&test.frame(vec![]))));
        assert!((0.3..0.7).contains(&seen[7]), "{seen:?}");
        test.app.set_word_lyrics(2, false);
        seen.extend((0..30).map(|_| text_opacity(&test.frame(vec![]))));
        assert!(seen.windows(2).all(|pair| (pair[1] - pair[0]).abs() <= 0.12), "{seen:?}");
        assert_eq!((seen.last(), test.app.lyrics_rev), (Some(&1.0), rev), "{seen:?}");
    }

    #[test]
    fn a_song_change_ends_the_fade() {
        let [seen, undisturbed] = [true, false].map(|is_fading| {
            let mut test = showing_tidal(Level::Lyrics);
            if is_fading {
                lrclib_has_words(&mut test);
            }
            frames(&mut test, 7);
            play(&mut test, 3);
            let mut seen = vec![text_opacity(&test.frame(vec![]))];
            test.events.send(Ev::Lyrics { track_id: 3, lyrics: Some(of_tidal("")) }).unwrap();
            seen.extend((0..60).map(|_| text_opacity(&test.frame(vec![]))));
            seen
        });
        assert!(undisturbed.contains(&1.0), "{undisturbed:?}");
        assert_eq!(seen, undisturbed);
    }

    #[test]
    fn the_same_lines_again_change_nothing() {
        let mut test = showing_tidal(Level::Lyrics);
        let rev = test.app.lyrics_rev;
        test.events.send(Ev::Lyrics { track_id: 2, lyrics: Some(of_tidal("")) }).unwrap();
        for _ in 0..30 {
            assert_eq!(text_opacity(&test.frame(vec![])), 1.0);
        }
        assert_eq!(test.app.lyrics_rev, rev);
    }
}
