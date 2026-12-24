//! Finds out how much of its sizes a theme can keep in a window so that the page and the play button have room.

use std::sync::Arc;

use eframe::egui::{Rect, Ui, Vec2};

use super::more::{with_room, Extras};
use crate::app::App;
#[cfg(test)]
use crate::theme::layout::inside;
use crate::theme::layout::{Drawing, Placed, What};
use crate::theme::read::has;
use crate::theme::room::{make_room, needed, Scale, Test};

const STEPS: usize = 7;

#[cfg(test)]
thread_local! {
    /// How often a factor was looked for.
    pub static LOOKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The drawings that were given room, for as long as every frame needs them.
#[derive(Default)]
pub struct PageRoom(Vec<Made>);

struct Made {
    asked: Asked,
    drawing: Arc<Drawing>,
    is_used: bool,
}

#[derive(PartialEq)]
struct Asked {
    drawing: Drawing,
    /// Where everything would be without more room.
    places: Vec<Rect>,
    window: Vec2,
    song: Option<u64>,
    is_shown: bool,
}

impl PageRoom {
    /// At the end of a frame.
    pub fn forget_unused(&mut self) {
        self.0.retain_mut(|made| std::mem::take(&mut made.is_used));
    }
}

impl App {
    /// `drawing` with smaller sizes, if the page or the play button has too little room where `placed` puts
    /// it. A view that is not shown is only estimated.
    pub(super) fn with_room_for_page(&mut self, ui: &Ui, drawing: &Drawing, placed: &[Placed], is_shown: bool) -> Option<Arc<Drawing>> {
        let window = ui.ctx().screen_rect().size();
        let needed = needed(window);
        let has_room = |placed: &[Placed]| needed.iter().all(|(test, least)| with_room(placed, window, *least, test).is_some());
        if !has(drawing, &needed[0].0) || has_room(placed) {
            return None;
        }
        // In every row, so that the room is enough wherever the "…" button will be.
        let extras = std::mem::replace(&mut self.rects.extras, Extras::Everywhere);
        let try_out = |app: &mut Self, drawing: &Drawing| {
            let placed = if is_shown { app.arranged(ui, drawing) } else { app.outline(ui, drawing) };
            has_room(&placed)
        };
        let asked = Asked {
            drawing: drawing.clone(),
            places: placed.iter().map(|placed| placed.rect).collect(),
            window,
            song: self.current.as_ref().map(|track| track.id),
            is_shown,
        };
        let known = self.page_room.0.iter().position(|made| made.asked == asked).map(|at| self.page_room.0.swap_remove(at));
        let made = known.map(|made| made.drawing).filter(|made| try_out(self, made)).unwrap_or_else(|| {
            let names: Vec<(&str, Vec2)> = needed.iter().filter_map(|(test, least)| Some((name_of(drawing, placed, *test)?, *least))).collect();
            Arc::new(largest(|scale| make_room(drawing, &names, window, scale), |drawing| try_out(self, drawing)))
        });
        self.rects.extras = extras;
        self.page_room.0.push(Made { asked, drawing: made.clone(), is_used: true });
        Some(made)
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

/// The drawing that keeps the most of its sizes. What is measured only shrinks if nothing else helps.
fn largest(make: impl Fn(Scale) -> Drawing, mut has_room: impl FnMut(&Drawing) -> bool) -> Drawing {
    #[cfg(test)]
    LOOKED.set(LOOKED.get() + 1);
    let fixed = |fixed: f32| Scale { fixed, measured: 1.0 };
    let whole = make(fixed(1.0));
    if has_room(&whole) {
        return whole;
    }
    let both = |factor: f32| Scale { fixed: factor, measured: factor };
    let smallest = make(fixed(0.0));
    let (mut best, scale): (Drawing, &dyn Fn(f32) -> Scale) =
        if has_room(&smallest) { (smallest, &fixed) } else { (make(both(0.0)), &both) };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..STEPS {
        let middle = f32::midpoint(low, high);
        let drawing = make(scale(middle));
        if has_room(&drawing) {
            (low, best) = (middle, drawing);
        } else {
            high = middle;
        }
    }
    best
}

/// Of several elements that pass the `test`, the one with the most room.
fn name_of<'d>(drawing: &'d Drawing, placed: &[Placed<'_>], test: Test) -> Option<&'d str> {
    fn collect<'d>(drawing: &'d Drawing, test: Test, names: &mut Vec<&'d str>) {
        for cell in &drawing.cells {
            match &cell.what {
                What::Group(inner, _) => collect(inner, test, names),
                What::Piece(piece) if test(piece) => names.push(&cell.name),
                What::Piece(_) => {}
            }
        }
    }
    let mut names = Vec::new();
    collect(drawing, test, &mut names);
    let area = |name: &str| placed.iter().find(|placed| placed.cell.name == name).map_or(0.0, |placed| placed.rect.area());
    names.into_iter().max_by(|a, b| area(a).total_cmp(&area(b)))
}
