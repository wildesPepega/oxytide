//! Synced lyrics: the line that is sung is bright from the moment it begins, the
//! rest fades with the distance and the whole column glides instead of jumping.
//! Where the words have times, the line lights up word by word instead.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Color32, FontId, Galley, Painter, Pos2, Rangef, Rect};

use crate::theme::color;
use crate::theme::look;
use crate::ui;

/// One timed line of lyrics. An empty `words` list is an instrumental break.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub start: f64,
    /// When the next line begins (or a guess for the last one).
    pub end: f64,
    /// The words of the line, for wrapping it.
    pub words: Vec<String>,
    /// Start and end of each of `words`, if a source gave them.
    pub sung: Option<Vec<(f64, f64)>>,
}

/// Longer than any song. An LRC file can say "inf" and "nan" too, and a `Duration` cannot hold them.
const LATEST: f64 = 24.0 * 60.0 * 60.0;

/// Turn the timed lines of an LRC file into lines with an end. One that never comes is left out.
pub fn build(lyrics: &crate::model::Lyrics, duration: f64) -> Vec<Line> {
    let synced: Vec<(usize, f64, &str)> = lyrics.synced.iter().enumerate().filter(|(_, (at, _))| *at < LATEST).map(|(n, (at, text))| (n, at.max(0.0), text.as_str())).collect();
    synced
        .iter()
        .enumerate()
        .map(|(i, &(n, start, text))| {
            let next = synced.get(i + 1).map_or_else(|| (start + 6.0).max(duration), |&(_, at, _)| at);
            let words: Vec<String> = text.split_whitespace().map(str::to_string).collect();
            let sung = lyrics.word_times.get(n).and_then(|times| word_times(times, words.len()));
            Line { start, end: next.max(start + 0.1), words, sung }
        })
        .collect()
}

/// None unless every word has a time that can be, in the order of the words.
fn word_times(times: &[(f64, f64)], words: usize) -> Option<Vec<(f64, f64)>> {
    let can_be = |&(start, end): &(f64, f64)| start.is_finite() && start <= end && end < LATEST;
    let fits = words > 0 && times.len() == words && times.iter().all(can_be) && times.windows(2).all(|pair| pair[0].0 <= pair[1].0);
    fits.then(|| times.iter().map(|&(start, end)| (start.max(0.0), end.max(0.0))).collect())
}

/// Seconds a line takes to make way for the next.
pub const CHANGE: f64 = 0.45;
/// How far away, in font sizes, the first line comes in from.
const WAY_IN: f32 = 6.0;

/// How far the ribbon of lines has run at `time`: from the first place to the second, and how much of that way.
/// `starts[i]` is where line `i` begins on it.
pub fn ribbon_at(lines: &[Line], starts: &[f32], time: f64, font: f32) -> (f32, f32, f32) {
    let place = |i: usize| starts.get(i).or(starts.last()).copied().unwrap_or(0.0);
    let sung = active_line(lines, time);
    let Some(next) = lines.get(sung.map_or(0, |i| i + 1)) else {
        let here = sung.map_or(0.0, place);
        return (here, here, 0.0);
    };
    // Of several lines at one time the last one is sung.
    let coming = place(active_line(lines, next.start).unwrap_or(0));
    let (here, since) = sung.map_or((coming - WAY_IN * font, f64::NEG_INFINITY), |i| (place(i), lines[i].start));
    let begins = (next.start - CHANGE).max(since);
    // `max` also takes a time that is not a number to the start
    let part = (((time - begins) / (next.start - begins)) as f32).max(0.0);
    (here, coming, smoothstep(0.0, 1.0, part))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub x: f32,
    pub stretch: f32,
}

/// A space between words, as a part of the font size.
const SPACE: f64 = 0.3;
/// The share of its time that a word fills.
const FILL: f64 = 0.92;
const SMALLEST_FONT: f64 = 9.0;

/// Widths and sizes within reason, so that no sum of them leaves the numbers.
fn size(points: f32) -> f64 {
    // `max` first: it also turns what is not a number into nothing
    f64::from(points.max(0.0)).min(1e9)
}

fn moment(at: f64) -> f64 {
    if at.is_finite() { at.clamp(-LATEST, LATEST) } else { 0.0 }
}

/// `natural`: the widths of the words; `times`: when each is sung; `space`: 0.3 of the font size.
///
/// A word stands where it is sung. Where that leaves no room, neighbours move aside together, by the least
/// sum of squares (pool adjacent violators over the room that is wanted before each word).
pub fn place(natural: &[f32], times: &[(f64, f64)], zoom: f32, space: f32) -> Vec<Placed> {
    let (zoom, space) = (size(zoom), size(space));
    let mut words: Vec<(f64, f64)> = Vec::with_capacity(natural.len());
    // of words that move together: the sum of the room each wants before it, and how many they are
    let mut pools: Vec<(f64, usize)> = Vec::new();
    let mut taken = 0.0;
    for (&width, &(start, end)) in natural.iter().zip(times) {
        let width = size(width);
        let stretch = if width > 0.0 { ((moment(end) - moment(start)) * zoom * FILL / width).clamp(0.85, 1.3) } else { 1.0 };
        words.push((taken, stretch));
        let mut pool = (moment(start) * zoom - taken, 1);
        while let Some(before) = pools.pop_if(|before| before.0 / before.1 as f64 > pool.0 / pool.1 as f64) {
            pool = (before.0 + pool.0, before.1 + pool.1);
        }
        pools.push(pool);
        taken += width * stretch + space;
    }
    let room = pools.iter().flat_map(|&(sum, count)| std::iter::repeat_n(sum / count as f64, count));
    words.into_iter().zip(room).map(|((taken, stretch), room)| Placed { x: (taken + room) as f32, stretch: stretch as f32 }).collect()
}

/// The zoom in points per second and the font size for word times.
///
/// At the font size `zoom · fit` a word and its space end before the next word is sung for 95 % of the words.
pub fn word_fit(natural_at_100: &[f32], times: &[(f64, f64)], half_height: f32) -> (f32, f32) {
    let mut fits: Vec<f64> = natural_at_100
        .iter()
        .zip(times.windows(2))
        .map(|(&width, pair)| (pair[1].0 - pair[0].0) / (size(width) + SPACE * 100.0) * 100.0)
        // Words sung at one moment never fit, and must not shrink all the others.
        .filter(|fit| fit.is_finite() && *fit > 0.0)
        .collect();
    let fifth = fits.len() / 20;
    let fit = if fits.is_empty() { f64::INFINITY } else { *fits.select_nth_unstable_by(fifth, f64::total_cmp).1 };
    let half = size(half_height);
    let zoom = (half * 0.5 / fit).clamp(220.0, 360.0);
    let font = (zoom * fit).min(half * 0.6).max(SMALLEST_FONT);
    (zoom as f32, font as f32)
}

/// The line being sung at `time` (a little early, so the eye can follow), if any has begun.
pub fn active_line(lines: &[Line], time: f64) -> Option<usize> {
    lines.partition_point(|l| l.start <= time).checked_sub(1)
}

// --------------------------------------------------------------------- word by word

/// How bright a word of the sung line is before it is sung.
pub const UNSUNG: f32 = 0.55;
/// Steps of the soft edge between what was sung and what comes.
const STEPS: usize = 6;

/// Seconds in which a word lights up. A source without the end of a word gives it all the time up to the next
/// one, so a word before a rest would creep.
fn sweep(word: &str, (start, end): (f64, f64)) -> f64 {
    let most = 0.2 + 0.07 * word.chars().count() as f64;
    (end - start).min(most).max(0.1)
}

/// How much of a word has been sung, from 0 to 1.
fn part_sung(word: &str, times: (f64, f64), time: f64) -> f32 {
    ((time - times.0) / sweep(word, times)).clamp(0.0, 1.0) as f32
}

impl Line {
    /// How many letters of the line have been sung, with one space between two words. `None` without times.
    pub fn letters_sung(&self, time: f64) -> Option<f32> {
        let (mut before, mut sung) = (0.0, 0.0);
        for (word, &times) in self.words.iter().zip(self.sung.as_ref()?) {
            let letters = word.chars().count() as f32;
            let part = part_sung(word, times, time);
            if part > 0.0 {
                // from where the word before ended, so that the light does not jump over the space
                let start = f32::max(before - 1.0, 0.0);
                sung = egui::lerp(start..=before + letters, part);
            }
            before += letters + 1.0;
        }
        Some(sung)
    }

    /// Seconds until the line looks different: none while a word lights up.
    fn next_word(&self, time: f64) -> Option<f64> {
        let words = self.words.iter().zip(self.sung.as_ref()?);
        let waits = words.filter(|(word, times)| time < times.0 + sweep(word, **times)).map(|(_, times)| (times.0 - time).max(0.0));
        waits.min_by(f64::total_cmp)
    }
}

/// Where the light ends in each row of `galley`, from its left, after so many letters.
pub fn fronts(galley: &Galley, letters: f32) -> Vec<f32> {
    let mut before = 0.0;
    let front = |row: &egui::epaint::text::Row| {
        let (count, here) = (row.glyphs.len() as f32, letters - before);
        before += count;
        if here <= 0.0 {
            return f32::NEG_INFINITY;
        }
        match row.glyphs.get(here as usize) {
            Some(glyph) => glyph.pos.x + glyph.advance_width * here.fract(),
            None => f32::INFINITY,
        }
    };
    galley.rows.iter().map(front).collect()
}

/// Paints text that is `lit` up to a front in each of its rows and `dim` beyond, which fades out over `soft` points.
pub fn paint_sung(painter: &Painter, pos: Pos2, galley: &Arc<Galley>, fronts: &[f32], soft: f32, [lit, dim]: [Color32; 2]) {
    let last = galley.rows.len().saturating_sub(1);
    for (i, (row, front)) in galley.rows.iter().zip(fronts).enumerate() {
        // letters reach beyond their row
        let top = if i == 0 { f32::NEG_INFINITY } else { pos.y + row.rect.top() };
        let bottom = if i == last { f32::INFINITY } else { pos.y + row.rect.bottom() };
        let part = |from: f32, to: f32, color: Color32| {
            let clip = painter.clip_rect().intersect(Rect::from_x_y_ranges(from..=to, top..=bottom));
            if clip.is_positive() && color.a() > 0 {
                painter.with_clip_rect(clip).galley_with_override_text_color(pos, Arc::clone(galley), color);
            }
        };
        if !front.is_finite() {
            part(f32::NEG_INFINITY, f32::INFINITY, if *front > 0.0 { lit } else { dim });
            continue;
        }
        let edge = Rangef::new(pos.x + front, pos.x + front + soft);
        let at = |step: usize| egui::lerp(edge.min..=edge.max, step as f32 / STEPS as f32);
        part(f32::NEG_INFINITY, edge.min, lit);
        for step in 0..STEPS {
            part(at(step), at(step + 1), lit.lerp_to_gamma(dim, (step as f32 + 0.5) / STEPS as f32));
        }
        part(edge.max, f32::INFINITY, dim);
    }
}

// ---------------------------------------------------------------------------- view

const FONT_SIZE: f32 = 32.0;
const ROW_HEIGHT: f32 = 42.0;
const LINE_GAP: f32 = 26.0;
/// Space left of the text (the column keeps the place it always had).
const TEXT_INSET: f32 = 36.0;
/// The glow around the sung line: rings of faint copies (distance in points, opacity).
const GLOW: [(f32, f32); 2] = [(1.3, 0.016), (3.6, 0.007)];
/// Width of the edge between what was sung of a word and what was not.
const SOFT: f32 = 14.0;
/// The column begins to move this many seconds before the next line is sung.
const LEAD: f64 = 0.25;
/// Seconds after the last manual scroll before the column follows the song again.
const MANUAL_HOLD: f64 = 2.8;

struct WordBox {
    x: f32,
    y: f32,
}

struct LineLayout {
    top: f32,
    height: f32,
    words: Vec<WordBox>,
}

/// The state of the lyrics column.
#[derive(Default)]
pub struct View {
    /// The song these lines belong to.
    pub track: Option<u64>,
    /// Which answer about that song's lyrics they are from.
    pub rev: u64,
    pub lines: Vec<Line>,
    /// Each letter in them once.
    pub letters: String,
    /// The line that is sung in this frame, for the view with one line, and how many of its letters were.
    pub sung: Option<usize>,
    pub letters_sung: Option<f32>,
    layout: Vec<LineLayout>,
    layout_width: f32,
    /// Content coordinate shown at the top of the column.
    scroll: f32,
    follow_after: f64,
    started: bool,
    /// Lines far from the sung one are softly blurred.
    pub depth: bool,
}

impl View {
    pub fn set(&mut self, track: u64, rev: u64, lyrics: &crate::model::Lyrics, duration: f64) {
        if self.track.replace(track) != Some(track) {
            self.started = false;
        }
        self.rev = rev;
        (self.sung, self.letters_sung) = (None, None);
        self.lines = build(lyrics, duration);
        let words = self.lines.iter().flat_map(|line| &line.words);
        self.letters = words.flat_map(|word| word.chars()).chain([' ']).collect::<BTreeSet<char>>().into_iter().collect();
        self.layout.clear();
        self.layout_width = 0.0;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    #[cfg(test)]
    pub fn scroll(&self) -> f32 {
        self.scroll
    }

    /// When the words have other widths.
    pub fn forget_layout(&mut self) {
        self.layout.clear();
        self.layout_width = 0.0;
    }

    fn lay_out(&mut self, ui: &egui::Ui, width: f32) {
        let font = FontId::proportional(FONT_SIZE);
        let measure = |text: &str| ui.painter().layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x;
        let space = measure("a a") - measure("aa");
        let mut top = 0.0;
        self.layout.clear();
        for line in &self.lines {
            let mut words = Vec::with_capacity(line.words.len());
            let (mut x, mut row) = (0.0_f32, 0.0_f32);
            for w in &line.words {
                let ww = measure(w);
                if x > 0.0 && x + ww > width {
                    x = 0.0;
                    row += 1.0;
                }
                words.push(WordBox { x, y: row * ROW_HEIGHT });
                x += ww + space;
            }
            let height = if line.words.is_empty() { ROW_HEIGHT * 0.8 } else { (row + 1.0) * ROW_HEIGHT };
            self.layout.push(LineLayout { top, height, words });
            top += height + LINE_GAP;
        }
        self.layout_width = width;
    }

    /// How long the column looks the same while the song plays on.
    fn next_change(&self, time: f64) -> Duration {
        let sung = active_line(&self.lines, time).map(|i| &self.lines[i]);
        if sung.is_some_and(|line| line.words.is_empty()) {
            return Duration::ZERO;
        }
        let next = self.lines.iter().flat_map(|line| [line.start - LEAD, line.start]).filter(|at| *at > time).fold(f64::INFINITY, f64::min);
        let next = sung.and_then(|line| line.next_word(time)).unwrap_or(f64::INFINITY).min(next - time);
        Duration::try_from_secs_f64(next).unwrap_or(ui::IDLE_REPAINT)
    }

    /// Says which line is sung at `time`, and in how many seconds that or its light changes.
    pub fn follow(&mut self, time: f64) -> Option<f64> {
        self.sung = active_line(&self.lines, time);
        let line = self.sung.map(|i| &self.lines[i]);
        self.letters_sung = line.and_then(|line| line.letters_sung(time));
        let next_line = self.lines.iter().find(|line| line.start > time).map(|line| line.start - time);
        line.and_then(|line| line.next_word(time)).into_iter().chain(next_line).min_by(f64::total_cmp)
    }

    /// Draw the column into the space that is left; returns the time of a clicked line.
    pub fn show(&mut self, ui: &mut egui::Ui, time: f64, playing: bool) -> Option<f64> {
        let rect = ui.available_rect_before_wrap();
        ui.allocate_rect(rect, egui::Sense::hover());
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let dt = ui::glide_time(&ctx);
        let inner = Rect::from_min_max(rect.min + egui::vec2(TEXT_INSET, 0.0), rect.max - egui::vec2(24.0, 0.0));
        if (inner.width() - self.layout_width).abs() > 0.5 || self.layout.len() != self.lines.len() {
            self.lay_out(ui, inner.width());
        }
        if self.layout.is_empty() {
            return None;
        }
        let painter = ui.painter_at(rect);

        // where the column wants to be: the sung line a bit above the middle
        let active = active_line(&self.lines, time + LEAD);
        let sung_now = active_line(&self.lines, time);
        let focus_y = rect.height() * 0.40;
        let target = match active {
            Some(i) => self.layout[i].top + self.layout[i].height * 0.5 - focus_y,
            None => -focus_y + 40.0,
        };
        // the wheel scrolls by hand for a moment
        let layer = ui.layer_id();
        let over = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| rect.contains(p) && ctx.layer_id_at(p).is_none_or(|l| l == layer));
        let wheel = if over { ctx.input(|i| i.smooth_scroll_delta.y) } else { 0.0 };
        if wheel != 0.0 {
            self.scroll -= wheel;
            self.follow_after = now + MANUAL_HOLD;
            ctx.request_repaint();
        }
        let content_end = self.layout.last().map_or(0.0, |l| l.top + l.height);
        if !self.started {
            self.scroll = target;
            self.started = true;
        } else if now >= self.follow_after {
            let k = 1.0 - (-dt * 6.5).exp();
            self.scroll += (target - self.scroll) * k;
            if (target - self.scroll).abs() > 0.3 {
                ui::repaint_in(&ctx, Duration::ZERO);
            }
        } else {
            ui::repaint_in(&ctx, Duration::from_millis(100));
        }
        self.scroll = self.scroll.clamp(-rect.height() * 0.6, content_end + rect.height() * 0.2);

        let font = FontId::proportional(FONT_SIZE);
        let pointer = ctx.input(|i| i.pointer.hover_pos()).filter(|&p| !ui::is_covered(ui) && ctx.layer_id_at(p).is_none_or(|l| l == layer));
        let mut seek = None;
        let view_mid = rect.height() * 0.5;

        for (i, (line, lay)) in self.lines.iter().zip(&self.layout).enumerate() {
            let y0 = rect.top() + lay.top - self.scroll;
            if y0 > rect.bottom() + 40.0 || y0 + lay.height < rect.top() - 40.0 {
                continue;
            }
            // brightness by distance from the middle of the column, fading out at both edges
            let dist = ((y0 + lay.height * 0.5 - rect.top() - view_mid).abs() / rect.height()).clamp(0.0, 1.0);
            let falloff = 1.0 - smoothstep(0.0, 0.62, dist);
            let edge = smoothstep(rect.top(), rect.top() + 70.0, y0 + lay.height * 0.5).min(1.0 - smoothstep(rect.bottom() - 90.0, rect.bottom(), y0 + lay.height * 0.5));
            // the scroll leads a little, but the highlighting follows the singing exactly, so the
            // last words of a line are not greyed out before they are sung
            let is_active = sung_now == Some(i);
            let line_rect = Rect::from_min_size(Pos2::new(inner.left(), y0), egui::vec2(inner.width(), lay.height));
            // only the part inside the column takes clicks: a line that scrolls past the top edge
            // must not cover the tabs (Lyrics / Credits) above it
            let hit = line_rect.expand2(egui::vec2(8.0, LINE_GAP * 0.5)).intersect(rect);
            let hovered = hit.is_positive() && pointer.is_some_and(|p| hit.contains(p));
            if hit.is_positive() {
                let resp = ui.interact(hit, ui.id().with(("lyric", i)), egui::Sense::click());
                if resp.hovered() {
                    ui::pointer_on_hover(&resp);
                }
                if resp.clicked() {
                    seek = Some(line.start);
                }
            }
            // the other lines stay well below the sung one, so it stands out at a glance
            let base = (0.14 + 0.15 * falloff + if hovered { 0.16 } else { 0.0 }).clamp(0.0, 1.0) * edge;

            if line.words.is_empty() {
                // instrumental break: three dots that light up one after the other
                let p = ((time - line.start) / (line.end - line.start).max(0.1)).clamp(0.0, 1.0) as f32;
                for k in 0..3 {
                    let lit = if is_active { (p * 3.0 - k as f32).clamp(0.0, 1.0) } else { 0.0 };
                    let a = (base + (1.0 - base) * lit * 0.9) * edge;
                    let r = 5.0 + 1.5 * lit;
                    painter.circle_filled(Pos2::new(inner.left() + 10.0 + k as f32 * 22.0, y0 + lay.height * 0.5), r, with_alpha_f(look().text, a));
                }
                continue;
            }

            for (n, (w, b)) in line.words.iter().zip(&lay.words).enumerate() {
                let pos = Pos2::new(inner.left() + b.x, y0 + b.y);
                let dim = with_alpha_f(look().text, base);
                if !is_active {
                    // far from the sung line the words go out of focus: a ring of faint copies
                    let blur = if self.depth { smoothstep(0.14, 0.60, dist) * 3.6 } else { 0.0 };
                    if blur > 0.5 {
                        painter.text(pos, egui::Align2::LEFT_TOP, w, font.clone(), with_alpha_f(look().text, base * 0.10));
                        for k in 0..8 {
                            let a = k as f32 * std::f32::consts::FRAC_PI_4;
                            painter.text(pos + egui::vec2(a.cos(), a.sin()) * blur, egui::Align2::LEFT_TOP, w, font.clone(), with_alpha_f(look().text, base * 0.022));
                        }
                    } else {
                        painter.text(pos, egui::Align2::LEFT_TOP, w, font.clone(), dim);
                    }
                    continue;
                }
                // the sung line is bright from its first moment, or each word once it is sung, with a faint glow around it
                let part = line.sung.as_ref().map_or(1.0, |times| part_sung(w, times[n], time));
                for (radius, alpha) in GLOW.map(|(radius, alpha)| (radius, alpha * part)) {
                    for k in 0..8 {
                        let a = k as f32 * std::f32::consts::FRAC_PI_4;
                        painter.text(pos + egui::vec2(a.cos(), a.sin()) * radius, egui::Align2::LEFT_TOP, w, font.clone(), with_alpha_f(look().text, alpha * edge));
                    }
                }
                let colors = [1.0, UNSUNG].map(|bright| with_alpha_f(look().text, bright * edge));
                let galley = painter.layout_no_wrap(w.clone(), font.clone(), colors[0]);
                let front = match part {
                    0.0 => f32::NEG_INFINITY,
                    1.0 => f32::INFINITY,
                    part => egui::lerp(-SOFT..=galley.size().x, part),
                };
                paint_sung(&painter, pos, &galley, &[front], SOFT, colors);
            }
        }
        if playing {
            ui::repaint_in(&ctx, self.next_change(time));
        } else if active.is_some() && now < self.follow_after {
            ui::repaint_in(&ctx, Duration::ZERO);
        }
        seek
    }
}

pub(crate) fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn with_alpha_f(c: Color32, a: f32) -> Color32 {
    color::with_alpha(c, (a.clamp(0.0, 1.0) * 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Lyrics;

    fn timed(synced: &[(f64, &str)], word_times: &[&[(f64, f64)]]) -> Lyrics {
        let synced = synced.iter().map(|&(at, text)| (at, text.to_string())).collect();
        Lyrics { synced, word_times: word_times.iter().map(|line| line.to_vec()).collect(), ..Lyrics::default() }
    }

    /// Numbers from 0 to 1, the same in every run.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 11) as f64 / (1_u64 << 53) as f64
        }
    }

    const FONT: f32 = 60.0;

    fn ribbon_at(lines: &[Line], starts: &[f32], time: f64, font: f32) -> f32 {
        let (from, to, part) = super::ribbon_at(lines, starts, time, font);
        from + (to - from) * part
    }

    fn lines_at(starts: &[f64]) -> Vec<Line> {
        build(&Lyrics { synced: starts.iter().map(|&at| (at, "la".to_string())).collect(), ..Lyrics::default() }, 300.0)
    }

    #[test]
    fn the_column_is_drawn_again_when_it_changes() {
        let mut view = View { lines: lines_at(&[10.0, 20.0]), ..View::default() };
        let next = |time| view.next_change(time).as_secs_f64();
        for (time, wanted) in [(0.0, 9.75), (9.75, 0.25), (12.0, 7.75), (19.8, 0.2), (25.0, 0.5)] {
            assert!((next(time) - wanted).abs() < 1e-6, "{} s from {time}", next(time));
        }
        view.lines[1].words.clear();
        assert_eq!(view.next_change(25.0), Duration::ZERO, "the dots of a break light up");
    }

    fn places(count: usize, dice: &mut Dice) -> Vec<f32> {
        let mut at = 0.0;
        (0..count).map(|_| {
            let here = at;
            at += FONT * (1.5 + dice.roll() as f32 * 10.0);
            here
        }).collect()
    }

    /// The lines of the demo and 200 sets of lines from very close to far apart, each with places on a ribbon.
    fn ribbons() -> Vec<(Vec<Line>, Vec<f32>)> {
        let mut dice = Dice(1);
        let mut sets = vec![build(&crate::demo::lyrics_with(true), 215.0)];
        for _ in 0..200 {
            let mut at = dice.roll() * 3.0;
            let count = 1 + (dice.roll() * 30.0) as usize;
            let starts: Vec<f64> = (0..count).map(|_| {
                let here = at;
                at += 0.01 + dice.roll().powi(3) * 8.0;
                here
            }).collect();
            sets.push(lines_at(&starts));
        }
        sets.into_iter().map(|lines| { let starts = places(lines.len(), &mut dice); (lines, starts) }).collect()
    }

    #[test]
    fn every_line_reaches_the_playhead_at_its_start() {
        for (lines, starts) in ribbons() {
            for (line, &start) in lines.iter().zip(&starts) {
                let at = ribbon_at(&lines, &starts, line.start, FONT);
                assert!((at - start).abs() <= 0.01, "{at} for {start} at {}", line.start);
            }
        }
    }

    #[test]
    fn the_ribbon_never_runs_backwards() {
        let mut sets = ribbons();
        for starts in [&[1.0, 1.2, 1.4, 1.6, 9.0][..], &[2.0, 5.0, 5.0, 8.0], &[0.0, 0.0]] {
            sets.push((lines_at(starts), places(starts.len(), &mut Dice(7))));
        }
        for (lines, starts) in sets {
            let mut before = f32::NEG_INFINITY;
            let end = lines.last().unwrap().start + 1.0;
            for step in 0..((end + 2.0) * 100.0) as usize {
                let time = step as f64 / 100.0 - 2.0;
                let at = ribbon_at(&lines, &starts, time, FONT);
                assert!(at.is_finite() && at >= before - 0.001, "{before} to {at} at {time}");
                before = at;
            }
            assert_eq!(before, *starts.last().unwrap());
        }
    }

    #[test]
    fn the_ribbon_does_not_jump_to_two_lines_at_the_same_time() {
        let (lines, starts) = (lines_at(&[2.0, 5.0, 5.0, 8.0]), [0.0, 100.0, 250.0, 500.0]);
        assert!((ribbon_at(&lines, &starts, 4.999_999, FONT) - 250.0).abs() < 0.01);
        assert_eq!(ribbon_at(&lines, &starts, 5.0, FONT), 250.0);
    }

    #[test]
    fn a_line_stays_until_the_change_begins() {
        let (lines, starts) = (lines_at(&[10.0, 14.0, 14.2]), [0.0, 300.0, 500.0]);
        assert_eq!(ribbon_at(&lines, &starts, 12.0, FONT), 0.0);
        assert_eq!(ribbon_at(&lines, &starts, 14.0 - CHANGE, FONT), 0.0);
        assert!(ribbon_at(&lines, &starts, 14.0 - CHANGE + 0.02, FONT) > 0.0);
        assert!((ribbon_at(&lines, &starts, 14.0 - CHANGE / 2.0, FONT) - 150.0).abs() < 0.01, "half the way in half the time");
        assert_eq!(ribbon_at(&lines, &starts, 14.0, FONT), 300.0, "no time to rest before the next one");
        assert!((ribbon_at(&lines, &starts, 14.1, FONT) - 400.0).abs() < 0.01);
    }

    #[test]
    fn the_first_line_comes_in_from_six_font_sizes_away() {
        let (lines, starts) = (lines_at(&[10.0, 20.0]), [40.0, 400.0]);
        for time in [-1.0, 0.0, 10.0 - CHANGE, f64::NEG_INFINITY, f64::NAN] {
            assert_eq!(ribbon_at(&lines, &starts, time, FONT), 40.0 - 6.0 * FONT, "{time}");
        }
        assert!((ribbon_at(&lines, &starts, 10.0 - CHANGE / 2.0, FONT) - (40.0 - 3.0 * FONT)).abs() < 0.01);
        assert_eq!(ribbon_at(&lines, &starts, 10.0, FONT), 40.0);
    }

    #[test]
    fn a_ribbon_of_odd_lines_stays_a_number() {
        let odd = [f64::NAN, -5.0, 30.0, 10.0, 10.0, f64::INFINITY, 1e300, 20.0, 0.0];
        let lines = lines_at(&odd);
        for starts in [&places(lines.len(), &mut Dice(3))[..], &[5.0], &[]] {
            for time in odd.into_iter().chain([15.0, 29.9, 31.0, f64::NEG_INFINITY, f64::MAX]) {
                assert!(ribbon_at(&lines, starts, time, FONT).is_finite(), "{time} of {}", starts.len());
                assert!(ribbon_at(&[], starts, time, FONT).is_finite(), "{time}");
            }
        }
    }

    fn assert_apart(placed: &[Placed], natural: &[f32], space: f32) {
        assert_eq!(placed.len(), natural.len());
        for (i, pair) in placed.windows(2).enumerate() {
            let end = pair[0].x + natural[i] * pair[0].stretch + space;
            assert!(end <= pair[1].x + 0.01, "word {i} ends at {end}, the next begins at {}", pair[1].x);
        }
        assert!(placed.iter().all(|word| word.x.is_finite() && (0.85..=1.3).contains(&word.stretch)), "{placed:?}");
    }

    /// Word widths and times of a song: mostly easy, now and then ten words in one second.
    fn words(dice: &mut Dice) -> (Vec<f32>, Vec<(f64, f64)>) {
        let mut at = dice.roll() * 5.0;
        let (mut natural, mut times) = (Vec::new(), Vec::new());
        for _ in 0..1 + (dice.roll() * 8.0) as usize {
            let is_rap = dice.roll() < 0.3;
            for _ in 0..if is_rap { 10 } else { 1 + (dice.roll() * 5.0) as usize } {
                let gap = if is_rap { 0.1 } else { dice.roll() * 1.5 };
                natural.push(if dice.roll() < 0.05 { 0.0 } else { 20.0 + dice.roll() as f32 * 280.0 });
                times.push((at, at + gap * (0.2 + dice.roll() * 2.0)));
                at += gap;
            }
            at += dice.roll() * 3.0;
        }
        (natural, times)
    }

    #[test]
    fn no_two_words_overlap_and_the_order_is_kept() {
        let mut dice = Dice(2);
        for _ in 0..200 {
            let (natural, times) = words(&mut dice);
            let zoom = 220.0 + dice.roll() as f32 * 140.0;
            assert_apart(&place(&natural, &times, zoom, 18.0), &natural, 18.0);
        }
    }

    #[test]
    fn a_word_starts_where_it_is_sung_if_there_is_room() {
        let times = [(1.0, 1.4), (3.0, 3.4), (6.0, 6.5), (20.0, 21.0)];
        let placed = place(&[60.0, 80.0, 40.0, 70.0], &times, 200.0, 18.0);
        assert_eq!(placed.iter().map(|word| word.x).collect::<Vec<_>>(), [200.0, 600.0, 1200.0, 4000.0]);
    }

    #[test]
    fn widths_stay_between_085_and_13() {
        let times = [(0.0, 0.01), (10.0, 19.0), (30.0, 31.0), (40.0, 39.0), (50.0, 51.0)];
        let placed = place(&[100.0, 100.0, 92.0, 100.0, 0.0], &times, 100.0, 30.0);
        let stretch: Vec<f32> = placed.iter().map(|word| word.stretch).collect();
        assert_eq!(stretch, [0.85, 1.3, 1.0, 0.85, 1.0], "too short, too long, as long as it is, backwards, no width");
        let mut dice = Dice(4);
        for _ in 0..50 {
            let (natural, times) = words(&mut dice);
            assert!(place(&natural, &times, 300.0, 18.0).iter().all(|word| (0.85..=1.3).contains(&word.stretch)));
        }
    }

    /// The isotonic regression by its min-max formula: slow, but not the same way twice.
    fn regression(wanted: &[f64]) -> Vec<f64> {
        let mean = |part: &[f64]| part.iter().sum::<f64>() / part.len() as f64;
        (0..wanted.len())
            .map(|i| (0..=i).map(|from| (i..wanted.len()).map(|to| mean(&wanted[from..=to])).fold(f64::INFINITY, f64::min)).fold(f64::NEG_INFINITY, f64::max))
            .collect()
    }

    #[test]
    fn fast_words_move_aside_by_the_least_amount() {
        // Each is sung for as long as it is wide, so it needs 100 points and a space of 30, and gets 125.
        let at = [1.0, 2.25, 3.5, 10.0];
        let times = at.map(|start| (start, start + 1.0 / 0.92));
        let placed = place(&[100.0; 4], &times, 100.0, 30.0);
        assert_eq!(placed.len(), 4);
        let moved: Vec<f32> = placed.iter().zip(at).map(|(word, start)| word.x - start as f32 * 100.0).collect();
        for (moved, least) in moved.iter().zip([-5.0, 0.0, 5.0, 0.0]) {
            assert!((moved - least).abs() < 0.001, "{placed:?}");
        }

        let mut dice = Dice(5);
        for _ in 0..30 {
            let (natural, times) = words(&mut dice);
            let placed = place(&natural, &times, 260.0, 18.0);
            assert_eq!(placed.len(), natural.len());
            let mut before = 0.0;
            let taken: Vec<f64> = natural.iter().zip(&placed).map(|(&width, word)| {
                let here = before;
                before += f64::from(width * word.stretch) + 18.0;
                here
            }).collect();
            let wanted: Vec<f64> = times.iter().zip(&taken).map(|(time, taken)| time.0 * 260.0 - taken).collect();
            for ((word, gap), taken) in placed.iter().zip(regression(&wanted)).zip(taken) {
                assert!((f64::from(word.x) - gap - taken).abs() < 0.05, "{} for {}", word.x, gap + taken);
            }
        }
    }

    #[test]
    fn a_line_of_very_many_words_and_odd_numbers_are_placed() {
        let many = vec![30.0; 1500];
        let times = vec![(1.0, 1.001); 1500];
        assert_apart(&place(&many, &times, 300.0, 18.0), &many, 18.0);
        let odd = [0.0, -1.0, f32::NAN, f32::INFINITY, f32::MAX];
        let odd_times = [(f64::NAN, 1.0), (1.0, f64::NAN), (f64::INFINITY, f64::INFINITY), (-1e300, 1e300), (f64::MAX, -f64::MAX)];
        for number in odd {
            for placed in [place(&odd, &odd_times, number, number), place(&[number; 5], &odd_times, 300.0, 18.0)] {
                assert!(placed.len() == 5 && placed.iter().all(|word| word.x.is_finite() && (0.85..=1.3).contains(&word.stretch)), "{number}: {placed:?}");
            }
        }
        assert!(place(&[], &[], 300.0, 18.0).is_empty());
    }

    /// How many of the words have room for themselves and a space before the next one is sung.
    fn fitting(natural: &[f32], times: &[(f64, f64)], (zoom, font): (f32, f32)) -> usize {
        let fits = |i: usize| times.get(i + 1).is_none_or(|next| f64::from((natural[i] + 30.0) * font / 100.0) <= (next.0 - times[i].0) * f64::from(zoom) + 0.001);
        (0..natural.len()).filter(|&i| fits(i)).count()
    }

    #[test]
    fn ninety_five_of_a_hundred_words_fit_at_the_chosen_zoom() {
        let mut dice = Dice(6);
        for half_height in [60.0, 130.0, 290.0] {
            for pace in [0.02, 0.2, 0.5, 1.0, 4.0] {
                let mut at = 0.0;
                let natural: Vec<f32> = (0..100).map(|_| 100.0 + dice.roll() as f32 * 250.0).collect();
                let times: Vec<(f64, f64)> = (0..100).map(|_| { let start = at; at += pace * (0.5 + dice.roll()); (start, at) }).collect();
                let (zoom, font) = word_fit(&natural, &times, half_height);
                assert!((220.0..=360.0).contains(&zoom) && font <= (half_height * 0.6).max(9.0), "{zoom} {font}");
                let fit = fitting(&natural, &times, (zoom, font));
                assert!(fit >= 95 || font == 9.0, "{fit} of 100 at {zoom} and {font}, {pace} s a word");
            }
        }
        let demo = build(&crate::demo::lyrics_with(true), 215.0);
        let natural: Vec<f32> = demo.iter().flat_map(|line| &line.words).map(|word| 55.0 * word.len() as f32).collect();
        let times: Vec<(f64, f64)> = demo.iter().filter_map(|line| line.sung.clone()).flatten().collect();
        assert_eq!(natural.len(), times.len());
        let fit = fitting(&natural, &times, word_fit(&natural, &times, 130.0));
        assert!(fit * 100 >= natural.len() * 95, "{fit} of {}", natural.len());
    }

    #[test]
    fn the_font_and_the_zoom_are_as_large_as_the_words_allow() {
        let times: Vec<(f64, f64)> = (0..20).map(|i| (f64::from(i) * 0.5, f64::from(i) * 0.5 + 0.4)).collect();
        assert_eq!(word_fit(&[170.0; 20], &times, 130.0), (260.0, 65.0));
        assert_eq!(word_fit(&[20.0; 20], &times, 130.0), (220.0, 78.0), "slow: no larger than 0.6 of the half height");
        assert_eq!(word_fit(&[970.0; 20], &times, 130.0), (360.0, 18.0), "fast: no more than 360 points a second");
    }

    #[test]
    fn word_times_nothing_can_be_measured_by_give_a_usable_size() {
        let at_once = vec![(1.0, 1.0); 10];
        let backwards: Vec<(f64, f64)> = (0..10).map(|i| (f64::from(10 - i), 11.0)).collect();
        let odd = vec![(f64::NAN, 1.0), (f64::INFINITY, 2.0), (f64::MAX, 3.0), (-f64::MAX, 4.0)];
        for times in [Vec::new(), vec![(1.0, 2.0)], at_once, backwards, odd] {
            for width in [0.0, 200.0, -30.0, f32::NAN, f32::INFINITY, f32::MAX] {
                for half_height in [0.0, 5.0, 130.0, -1.0, f32::NAN, f32::INFINITY] {
                    let (zoom, font) = word_fit(&vec![width; times.len()], &times, half_height);
                    assert!((220.0..=360.0).contains(&zoom) && font >= 9.0 && font.is_finite(), "{zoom} {font} for {times:?}, {width}, {half_height}");
                }
            }
        }
        // Words sung at the same moment do not decide the size of all the others.
        let mut times: Vec<(f64, f64)> = (0..20).map(|i| (f64::from(i) * 0.5, f64::from(i) * 0.5)).collect();
        times.extend([(9.5, 9.5); 5]);
        assert_eq!(word_fit(&[170.0; 25], &times, 130.0), (260.0, 65.0));
    }

    #[test]
    fn word_times_that_do_not_match_the_words_are_dropped() {
        let good: &[(f64, f64)] = &[(1.0, 1.5), (1.0, 1.0)];
        for bad in [&[(2.0, 3.0)][..], &[(2.0, 3.0); 3], &[(f64::NAN, 3.0), (3.0, 4.0)], &[(2.0, f64::INFINITY), (3.0, 4.0)], &[(2.0, 1.5), (3.0, 4.0)], &[(3.0, 4.0), (2.0, 5.0)], &[(2.0, 3.0), (1e21, 1e22)]] {
            let lines = build(&timed(&[(1.0, "so it"), (2.0, "goes on")], &[good, bad]), 100.0);
            assert_eq!(lines[0].sung.as_deref(), Some(good), "{bad:?}");
            assert_eq!(lines[1].sung, None, "{bad:?}");
        }
    }

    #[test]
    fn word_times_stay_with_their_line() {
        let lines = build(&timed(&[(f64::NAN, "never"), (-2.0, "so"), (5.0, ""), (6.0, "on")], &[&[(1.0, 2.0)], &[(-2.0, -1.0)], &[], &[(6.0, 7.0)]]), 100.0);
        assert_eq!(lines.iter().map(|line| line.sung.clone()).collect::<Vec<_>>(), [Some(vec![(0.0, 0.0)]), None, Some(vec![(6.0, 7.0)])]);
    }

    #[test]
    fn no_times_are_made_up_for_words() {
        let lines = build(&timed(&[(1.0, "so it"), (2.0, ""), (3.0, "goes on")], &[]), 100.0);
        assert!(lines.iter().all(|line| line.sung.is_none()), "{lines:?}");
    }

    #[test]
    fn letters_light_up_while_their_word_is_sung() {
        let lines = build(&timed(&[(1.0, "so it goes")], &[&[(1.0, 1.2), (2.0, 9.0), (9.0, 9.0)]]), 20.0);
        let sung = |time| lines[0].letters_sung(time).unwrap();
        for (time, wanted) in [(0.0, 0.0), (1.0, 0.0), (1.1, 1.0), (1.2, 2.0), (1.9, 2.0), (2.17, 3.5), (5.0, 5.0), (9.05, 7.5), (9.1, 10.0), (19.0, 10.0)] {
            assert!((sung(time) - wanted).abs() < 1e-3, "{} at {time}", sung(time));
        }
        assert_eq!(lines_at(&[1.0])[0].letters_sung(5.0), None);
    }

    #[test]
    fn a_line_is_drawn_all_the_time_only_while_a_word_lights_up() {
        let mut view = View { lines: build(&timed(&[(1.0, "so it"), (5.0, "on")], &[&[(1.5, 1.6), (3.0, 5.0)], &[(5.0, 6.0)]]), 20.0), ..View::default() };
        for (time, wanted) in [(1.0, 0.5), (1.55, 0.0), (2.0, 1.0), (3.1, 0.0), (4.0, 0.75), (5.1, 0.0)] {
            assert!((view.next_change(time).as_secs_f64() - wanted).abs() < 1e-6, "{:?} from {time}", view.next_change(time));
        }
        assert!((view.follow(0.4).unwrap() - 0.6).abs() < 1e-9 && view.sung.is_none());
        assert!((view.follow(4.0).unwrap() - 1.0).abs() < 1e-9 && view.sung == Some(0) && view.letters_sung == Some(5.0));
        assert_eq!(view.follow(7.0), None);
    }

    #[test]
    fn the_demo_gives_every_word_a_time() {
        let lyrics = crate::demo::lyrics_with(true);
        let lines = build(&lyrics, 215.0);
        assert!(lines.iter().all(|line| line.sung.is_some() != line.words.is_empty()), "{lines:?}");
        for line in &lines {
            let mut at = line.start;
            for (word, &(start, end)) in line.words.iter().zip(line.sung.iter().flatten()) {
                assert_eq!(start, at, "{word}");
                let length = 0.18 + 0.05 * word.chars().count() as f64;
                assert!((end - (start + length).min(line.end)).abs() < 1e-9, "{word}: {start} to {end}");
                at = end;
            }
        }
    }

    #[test]
    fn lines_end_where_the_next_begins_and_empty_ones_are_breaks() {
        let lines = build(&timed(&[(10.0, "So send a signal"), (14.0, ""), (20.0, "Next line")], &[]), 200.0);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].words, ["So", "send", "a", "signal"]);
        assert!((lines[0].end - 14.0).abs() < 1e-9);
        assert!(lines[1].words.is_empty(), "an empty line is a break");
        assert!((lines[2].end - 200.0).abs() < 1e-9, "the last one lasts until the song ends");
    }

    #[test]
    fn times_that_no_song_has_do_not_get_into_the_lines() {
        let odd = [(f64::NEG_INFINITY, "a"), (-3.0, "b"), (f64::NAN, "c"), (5.0, "d"), (1e21, "e"), (f64::INFINITY, "f"), (LATEST, "g")];
        let lines = build(&timed(&odd, &[]), 200.0);
        let shown: Vec<(f64, &str)> = lines.iter().map(|line| (line.start, line.words[0].as_str())).collect();
        assert_eq!(shown, [(0.0, "a"), (0.0, "b"), (5.0, "d")]);
        assert!((lines[2].end - 200.0).abs() < 1e-9);
    }

    #[test]
    fn finds_the_sung_line() {
        let lines = build(&timed(&[(5.0, "a"), (10.0, "b"), (15.0, "c")], &[]), 100.0);
        assert_eq!(active_line(&lines, 2.0), None);
        assert_eq!(active_line(&lines, 5.0), Some(0));
        assert_eq!(active_line(&lines, 12.0), Some(1));
        assert_eq!(active_line(&lines, 99.0), Some(2));
    }
}
