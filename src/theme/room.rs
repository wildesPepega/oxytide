//! Gives the page and the play button room in drawings whose sizes would leave them too little.

use std::cmp::Ordering;

use eframe::egui::{vec2, Vec2};

use super::layout::{Drawing, Length, Room, Size, What};
use super::parts::{Element, GroupStyle, Piece};
use crate::ui;

/// With less, the search page does not show its field and the first row of a list.
pub const PAGE: Vec2 = Vec2::splat(240.0);
pub const PLAY: Vec2 = vec2(ui::PLAY_BUTTON, ui::ICON_BUTTON);

pub type Test = fn(&Piece) -> bool;

/// How much of each size is left.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Scale {
    /// Of the lengths in the file.
    pub fixed: f32,
    /// Of what `auto` measures.
    pub measured: f32,
}

/// What the main view must have, and the room for it in this window. Together they never ask for more than
/// the window has.
pub fn needed(window: Vec2) -> [(Test, Vec2); 2] {
    [(|piece| piece.element == Element::Content, PAGE.min(window / 2.0)), (Piece::has_play, PLAY.min(window / 4.0))]
}

/// `drawing` with smaller sizes around these elements, by their names, and with columns and rows for them that
/// are never shorter than they need.
pub fn make_room(drawing: &Drawing, needed: &[(&str, Vec2)], window: Vec2, scale: Scale) -> Drawing {
    let mut drawing = drawing.clone();
    fit(&mut drawing, needed, window, scale);
    drawing
}

/// The answer is about how much the drawing needs so that the elements get their room.
fn fit(drawing: &mut Drawing, needed: &[(&str, Vec2)], window: Vec2, scale: Scale) -> Vec2 {
    let shrink = |lengths: &mut [Length]| lengths.iter_mut().for_each(|length| *length = length.times(scale.fixed));
    for size in drawing.columns.iter_mut().chain(&mut drawing.rows) {
        *size = size.times(scale.fixed);
    }
    shrink(&mut drawing.padding);
    shrink(std::slice::from_mut(&mut drawing.column_gap));
    shrink(std::slice::from_mut(&mut drawing.row_gap));

    let mut room = Room { columns: vec![0.0; drawing.columns.len()], rows: vec![0.0; drawing.rows.len()], measured: scale.measured };
    for cell in &mut drawing.cells {
        let size = match &mut cell.what {
            What::Group(inner, GroupStyle(style)) if has_one(inner, needed) => {
                shrink(&mut style.padding);
                fit(inner, needed, window, scale)
            }
            What::Piece(piece) => {
                let Some((_, size)) = needed.iter().find(|(name, _)| *name == cell.name) else { continue };
                shrink(&mut piece.style.padding);
                (*size + around(&piece.style.padding, window)).min(window)
            }
            What::Group(..) => continue,
        };
        for (least, sizes, tracks, size) in
            [(&mut room.columns, &drawing.columns, &cell.columns, size.x), (&mut room.rows, &drawing.rows, &cell.rows, size.y)]
        {
            if let Some(track) = tracks.clone().max_by(|a, b| growth(&sizes[*a], &sizes[*b], window)) {
                least[track] = least[track].max(size);
            }
        }
    }
    let length = |sizes: &[Size], least: &[f32], gap: Length| {
        let tracks = sizes.iter().zip(least).map(|(size, least)| size.fixed(0.0, window).unwrap_or(0.0).max(*least));
        tracks.sum::<f32>() + points(gap, window) * (sizes.len() - 1) as f32
    };
    let size = vec2(length(&drawing.columns, &room.columns, drawing.column_gap), length(&drawing.rows, &room.rows, drawing.row_gap));
    drawing.room = Some(room);
    (size + around(&drawing.padding, window)).min(window)
}

fn has_one(drawing: &Drawing, needed: &[(&str, Vec2)]) -> bool {
    drawing.cells.iter().any(|cell| match &cell.what {
        What::Group(inner, _) => has_one(inner, needed),
        What::Piece(_) => needed.iter().any(|(name, _)| *name == cell.name),
    })
}

/// Orders sizes by which of them should be longer: at the end are those that take what is left.
fn growth(a: &Size, b: &Size, window: Vec2) -> Ordering {
    let rank = |size: &Size| match size {
        Size::Fr(weight) => (2, *weight),
        Size::Auto | Size::AutoOf(_) => (1, 0.0),
        Size::Fixed(_) | Size::Clamp(..) => (0, size.fixed(window.min_elem(), window).unwrap_or(0.0)),
    };
    let (a, b) = (rank(a), rank(b));
    a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
}

/// What `%` refers to is only known once everything is laid out, so that counts as nothing.
fn points(length: Length, window: Vec2) -> f32 {
    Size::Fixed(length).fixed(0.0, window).unwrap_or(0.0)
}

fn around(padding: &[Length; 4], window: Vec2) -> Vec2 {
    let [top, right, bottom, left] = padding.map(|length| points(length, window));
    vec2(left + right, top + bottom)
}
