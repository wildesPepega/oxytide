//! The lyrics on the timeline: how large they are, and where each line or word stands.

use eframe::egui::{self, FontFamily};

use super::large_text::{LargeText, Text};
use crate::lyrics::{self, place, word_fit, Placed};
use crate::ui;

/// The largest font, as a share of the half height of the timeline.
const OF_HALF: f32 = 0.62;
/// How much of the window the widest line may take.
const OF_WIDTH: f32 = 0.62;
/// Between two lines, in font sizes.
const GAP: f32 = 1.5;
/// Between two words, in font sizes. [`word_fit`] counts on it.
const SPACE: f32 = 0.3;
/// Nobody sings that much at once, and egui lays out every letter of a text even if the window ends before.
const LONGEST: usize = 1000;
const STEP: f32 = 4.0;
const LEAST_STEP: f32 = 12.0;
const SMALLEST: f32 = 9.0;

/// Belongs to the lyrics of one song.
#[derive(Default)]
pub struct Ribbon {
    /// The song and [`lyrics::View::rev`].
    of: Option<(u64, u64)>,
    /// Lines, or words if each has a time.
    pub texts: Vec<String>,
    /// Of `texts`, at a font size of 1.
    pub widths: Vec<f32>,
    /// Of the words. `None`: `texts` are lines.
    times: Option<Vec<(f64, f64)>>,
    letters: String,
    /// The half height and the width that `wanted` and `zoom` are for.
    room: Option<(f32, f32)>,
    wanted: f32,
    zoom: f32,
    /// The font size that `places` are for.
    pub font: f32,
    pub places: Places,
}

pub enum Places {
    /// Where each line begins, in points.
    Lines(Vec<f32>),
    /// Where each word stands at `zoom` points a second.
    Words { places: Vec<Placed>, zoom: f32 },
}

impl Default for Places {
    fn default() -> Self {
        Self::Lines(Vec::new())
    }
}

pub fn family() -> FontFamily {
    ui::display_family()
}

/// Whole steps, so that a window that changes its size does not fill the font texture with sizes.
fn step_down(size: f32) -> f32 {
    let step = (size / STEP).floor() * STEP;
    if step >= LEAST_STEP { step } else { SMALLEST }
}

impl Ribbon {
    pub fn has_lyrics(&self) -> bool {
        self.widths.iter().any(|width| *width > 0.0)
    }

    /// The points per second that word times ask for.
    pub fn zoom(&self) -> Option<f32> {
        self.times.as_ref().map(|_| self.zoom)
    }

    /// Before the font texture is filled: finds the size for a timeline of this half height and width.
    pub fn measure(&mut self, ctx: &egui::Context, large_text: &mut LargeText, view: &lyrics::View, half: f32, width: f32) {
        let Some(track) = view.track.filter(|_| !view.lines.is_empty()) else { return *self = Self::default() };
        if self.of != Some((track, view.rev)) {
            *self = Self { of: Some((track, view.rev)), letters: view.letters.clone(), ..Self::default() };
            let with_words = || view.lines.iter().filter(|line| !line.words.is_empty());
            let cut = |text: String| text.chars().take(LONGEST).collect::<String>();
            if with_words().all(|line| line.sung.is_some()) {
                self.texts = with_words().flat_map(|line| line.words.iter().cloned().map(cut)).collect();
                self.times = Some(with_words().filter_map(|line| line.sung.clone()).flatten().collect());
            } else {
                self.texts = view.lines.iter().map(|line| cut(line.words.join(" "))).collect();
            }
            self.widths = large_text.widths(ctx, &family(), &self.texts);
        }
        let room = (step_down(half * OF_HALF) / OF_HALF, width);
        if self.room.replace(room) == Some(room) {
            return;
        }
        self.wanted = step_down(if let Some(times) = &self.times {
            let natural: Vec<f32> = self.widths.iter().map(|width| width * 100.0).collect();
            let (zoom, font) = word_fit(&natural, times, room.0);
            self.zoom = zoom;
            font
        } else {
            let widest = self.widths.iter().copied().fold(0.0, f32::max);
            (room.0 * OF_HALF).min(OF_WIDTH * width / widest)
        });
    }

    /// Everything that is shown of it during the song.
    pub fn text(&self) -> Option<Text> {
        self.has_lyrics().then(|| Text { family: family(), size: self.wanted, parts: vec![self.letters.clone()], windows: f32::INFINITY })
    }

    /// When the font texture has its letters.
    pub fn lay_out(&mut self, large_text: &LargeText) {
        let limited = large_text.limited(self.wanted);
        let font = if limited == self.wanted { limited } else { step_down(limited).min(limited) };
        let is_there = match &self.places {
            Places::Lines(starts) => self.times.is_none() && starts.len() == self.texts.len(),
            Places::Words { places, zoom } => self.times.is_some() && places.len() == self.texts.len() && *zoom == self.zoom,
        };
        if is_there && self.font == font {
            return;
        }
        self.font = font;
        let widths = self.widths.iter().map(|width| width * font);
        self.places = if let Some(times) = &self.times {
            let natural: Vec<f32> = widths.collect();
            Places::Words { places: place(&natural, times, self.zoom, SPACE * font), zoom: self.zoom }
        } else {
            let mut next = 0.0;
            let start = |width: f32| {
                let start = next;
                next += width + GAP * font;
                start
            };
            Places::Lines(widths.map(start).collect())
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_go_down_in_steps_of_four_and_end_at_nine() {
        let steps = [75.3, 72.0, 71.9, 12.0, 11.9, 0.0, -5.0, f32::NAN, f32::NEG_INFINITY].map(step_down);
        assert_eq!(steps, [72.0, 72.0, 68.0, 12.0, 9.0, 9.0, 9.0, 9.0, 9.0]);
    }
}
