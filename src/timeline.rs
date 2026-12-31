//! One time axis for the songs of the queue: its zoom levels, the playhead and the waveform's bars.

use std::collections::HashMap;

use eframe::egui::Rangef;

use crate::envelope::Envelope;
use crate::lyrics::smoothstep;

pub const NO_LENGTH: f64 = 180.0;
pub const LONGEST_IN_QUEUE: f64 = 600.0;

/// Lengths come from the network; within these every zoom stays finite.
const SHORTEST: f64 = 1.0;
const LONGEST: f64 = 24.0 * 60.0 * 60.0;
/// The lyrics zoom of line times, in points a second.
const LINE_ZOOM: f32 = 235.0;
/// The share of the window left and right of the row on the queue level.
const MARGIN: f32 = 0.032;
/// How far off, in seconds, the view begins to glide instead of being there at once.
const JUMP: f64 = 1.5;
/// A position that is corrected by this much, in seconds, is still the song playing on.
const CORRECTION: f64 = 0.05;
/// Points that are not seen.
const UNSEEN: f64 = 0.25;
const ROW_HOLD: f64 = 4.0;
/// How fast bars get to a new height, as [`share_of_way`] takes it.
const RISE: f32 = 4.0;
/// The same for changes that use the frames that come anyway: with 160 ms between them, none is seen as a step.
const DRIFT: f32 = 1.0;
/// Bars that are off by more than this share of their height glide. While the least reference sinks they stay
/// behind by up to 0.07.
const JUMPS: f32 = 0.15;
/// Half a point of the highest bar.
const THERE: f32 = 5e-3;
/// The covers take the mouse above this [`View::far`]. A drag moves the row by its points divided by `far`,
/// so never by more than twice its way.
pub const TOUCHABLE_FAR: f32 = 0.5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Queue,
    Song,
    Lyrics,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Wish {
    #[default]
    Auto,
    Level(Level),
    Free(f32),
}

/// A song on the axis. `start` counts from the start of the current song, so the one before it is negative.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub index: usize,
    pub id: u64,
    pub start: f64,
    pub length: f64,
    pub has_length: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Axis {
    pub spans: Vec<Span>,
    pub current: usize,
}

impl Axis {
    /// `songs`: place in the queue, id and length in play order; `current` is a place in `songs`.
    pub fn new(songs: &[(usize, u64, f64)], current: usize) -> Self {
        let current = current.min(songs.len().saturating_sub(1));
        let mut spans: Vec<Span> = songs
            .iter()
            .map(|&(index, id, length)| {
                let has_length = length.is_finite() && length > 0.0;
                let length = if has_length { length.clamp(SHORTEST, LONGEST) } else { NO_LENGTH };
                Span { index, id, start: 0.0, length, has_length }
            })
            .collect();
        let mut start = 0.0;
        for span in &mut spans[current..] {
            span.start = start;
            start += span.length;
        }
        let mut start = 0.0;
        for span in spans[..current].iter_mut().rev() {
            start -= span.length;
            span.start = start;
        }
        Self { spans, current }
    }

    pub fn at(&self, time: f64) -> Option<(&Span, f64)> {
        let (first, end) = self.ends();
        if !(first..=end).contains(&time) {
            return None;
        }
        let span = self.spans.iter().rfind(|span| span.start <= time)?;
        Some((span, (time - span.start).min(span.length)))
    }

    pub fn ends(&self) -> (f64, f64) {
        match (self.spans.first(), self.spans.last()) {
            (Some(first), Some(last)) => (first.start, last.start + last.length),
            _ => (0.0, 0.0),
        }
    }

    /// The seconds that the queue level shows at once.
    pub fn nine(&self) -> f64 {
        let before = self.current.saturating_sub(1);
        self.spans.iter().take(self.current + 8).skip(before).map(|span| span.length.min(LONGEST_IN_QUEUE)).sum()
    }

    fn own_place(&self) -> f64 {
        self.spans.get(self.current.saturating_sub(1)).map_or(0.0, |span| span.start)
    }

    fn within_row_ends(&self, row: f64) -> f64 {
        let start = |span: Option<&Span>| span.map_or(0.0, |span| span.start);
        row.min(start(self.spans.last())).max(start(self.spans.first()))
    }
}

/// The songs that are on an axis exactly once, by id.
fn single(axis: &Axis) -> HashMap<u64, &Span> {
    let mut songs = HashMap::new();
    for span in &axis.spans {
        songs.entry(span.id).and_modify(|song| *song = None).or_insert(Some(span));
    }
    songs.into_iter().filter_map(|(id, song)| Some((id, song?))).collect()
}

/// The entries of the queue that are on both axes. A song that is on both exactly once is itself. One that
/// repeats goes by its index, as the one edit of the queue has shifted it that explains the most entries.
/// In a queue that has not changed the index is enough.
fn shared<'a, 'b>(before: &'a Axis, after: &'b Axis) -> Vec<(&'a Span, &'b Span)> {
    let places: HashMap<usize, &Span> = after.spans.iter().map(|span| (span.index, span)).collect();
    let shifted = |song: &Span, shift: isize| {
        let span = places.get(&song.index.checked_add_signed(shift)?).copied()?;
        (span.id == song.id).then_some(span)
    };
    let (once_before, once_after) = (single(before), single(after));
    let itself = |song: &Span| once_before.get(&song.id).and(once_after.get(&song.id)).copied();

    // An axis ends before a long queue does, so two copies of a song can be on one axis each: the indices have to
    // outnumber such pairs. The last song tells an advance from a removal where the same song fills the queue.
    let same: Vec<_> = before.spans.iter().filter_map(|song| Some((song, shifted(song, 0)?))).collect();
    let elsewhere = before.spans.iter().filter(|song| itself(song).is_some_and(|span| span.index != song.index)).count();
    if before.spans.last().is_some_and(|last| places.contains_key(&last.index))
        && before.spans.iter().all(|song| places.get(&song.index).is_none_or(|span| span.id == song.id))
        && same.len() > elsewhere
    {
        return same;
    }

    let current = before.spans.get(before.current).zip(after.spans.get(after.current)).filter(|(old, new)| old.id == new.id);
    let current = current.map(|(old, new)| (old.index, new.index as isize - old.index as isize));
    // the shift of an entry if those from `from` on have shifted by `by`
    let shift_of = |index: usize, (from, by): (usize, isize)| {
        if index >= from {
            Some(by)
        } else {
            (index < from.saturating_add_signed(by.min(0))).then_some(0)
        }
    };
    // where two edits explain as much, the current song is still the current one
    let keeps_current = |edit| current.is_some_and(|(index, shift)| shift_of(index, edit) == Some(shift));

    // one edit of the queue: what lies behind it has shifted, what was removed there is gone
    let mut by_index: Vec<&Span> = before.spans.iter().collect();
    by_index.sort_unstable_by_key(|song| song.index);
    let count = |songs: &[&Span], shift| songs.iter().filter(|song| shifted(song, shift).is_some()).count();
    let mut edit = (usize::MAX, 0);
    let mut best = (same.len(), keeps_current(edit));
    for shift in [-1, 1].into_iter().chain(current.map(|(_, shift)| shift)) {
        let mut behind = count(&by_index, shift);
        let mut ahead = 0;
        let mut kept = by_index.iter().peekable();
        for song in &by_index {
            while let Some(song) = kept.next_if(|kept| kept.index < song.index.saturating_add_signed(shift.min(0))) {
                ahead += usize::from(shifted(song, 0).is_some());
            }
            let score = (ahead + behind, keeps_current((song.index, shift)));
            if score > best {
                (edit, best) = ((song.index, shift), score);
            }
            behind -= usize::from(shifted(song, shift).is_some());
        }
    }
    let pair = |song: &Span| itself(song).or_else(|| shifted(song, shift_of(song.index, edit)?));
    let pairs: Vec<_> = before.spans.iter().filter_map(|song| Some((song, pair(song)?))).collect();
    if !pairs.is_empty() {
        return pairs;
    }
    let nearest = |song: &Span| after.spans.iter().filter(|span| span.id == song.id).min_by_key(|span| span.index.abs_diff(song.index));
    before.spans.iter().filter_map(|song| Some((song, nearest(song)?))).collect()
}

/// The entry that had this index in the queue of `before`, on the axis `after`.
pub fn same_entry<'a>(before: &Axis, index: usize, after: &'a Axis) -> Option<&'a Span> {
    shared(before, after).into_iter().find(|(old, _)| old.index == index).map(|(_, new)| new)
}

/// Natural logarithms of points per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zooms {
    pub queue: f32,
    pub song: f32,
    pub lyrics: f32,
}

/// How far inside `area`, the timeline, the row on the queue level starts and ends. What a design leaves free
/// beside the timeline is part of the margin, so the row lies at the same place with any padding.
pub fn margins(area: Rangef, window: Rangef) -> [f32; 2] {
    let margin = MARGIN * window.span();
    [area.min - window.min, window.max - area.max].map(|free| (margin - free).clamp(0.0, margin.max(0.0)))
}

/// `lyrics`: the points per second that word times ask for, `None` without them.
pub fn zooms(width: f32, margins: [f32; 2], axis: &Axis, lyrics: Option<f32>) -> Zooms {
    let row = f64::from((width - margins[0] - margins[1]).max(1.0));
    let width = f64::from(width.max(1.0));
    let length = axis.spans.get(axis.current).map_or(NO_LENGTH, |span| span.length);
    let song = (0.8 * width / length).ln() as f32;
    // 0.635 is ln(1 / 0.53): a short queue must not look like the song level
    let queue = ((row / axis.nine()).ln() as f32).min(song - 0.635);
    let lyrics = lyrics.unwrap_or(LINE_ZOOM).ln();
    let lyrics = if lyrics.is_finite() { lyrics.max(song + 0.1) } else { song + 0.1 };
    Zooms { queue, song, lyrics }
}

#[derive(Clone, Copy, Debug)]
pub struct Now {
    pub time: f64,
    /// The clock that [`View::move_row`] is told the time of.
    pub clock: f64,
    pub is_dragged: bool,
    pub has_lyrics: bool,
    pub width: f32,
    /// See [`margins`].
    pub margins: [f32; 2],
    pub playhead: f32,
    /// While the view opens: the x that the playhead comes from, and how much of its way it has behind it.
    pub comes_from: Option<(f32, f32)>,
}

pub fn share_of_way(rate: f32, dt: f32) -> f32 {
    1.0 - (-dt * rate).exp()
}

fn glide(value: &mut f32, goal: f32, share: f32) -> bool {
    if *value == goal {
        return false;
    }
    *value += (goal - *value) * share;
    if (goal - *value).abs() < 5e-4 {
        *value = goal;
    }
    true
}

#[derive(Default)]
pub struct View {
    zoom: f32,
    /// The zooms as far as the view has followed them: held against a new song's own at once,
    /// the playhead would jump at a song change. `None` until the view is open.
    followed: Option<Zooms>,
    shown: Option<f64>,
    /// The real time of the last frame, while the shown time glides to it.
    chased: Option<f64>,
    row: Option<f64>,
    moved_at: Option<f64>,
    is_held: bool,
    wish: Wish,
    has_lyrics: bool,
}

impl View {
    pub fn open(&mut self, wish: Wish, zooms: Zooms) {
        *self = Self { zoom: zooms.song, followed: Some(zooms), wish, ..Self::default() };
    }

    pub fn wish(&mut self, wish: Wish) {
        self.wish = wish;
    }

    pub fn wished(&self) -> Wish {
        self.wish
    }

    /// A positive `delta` zooms out: the browser's sign, the opposite of egui's scroll delta.
    pub fn wheel(&mut self, delta: f32, zooms: Zooms, has_lyrics: bool) {
        self.has_lyrics = has_lyrics;
        if delta == 0.0 || !delta.is_finite() {
            return;
        }
        let goal = self.goal(zooms) - delta * 0.0035;
        // at a stop the wish is the level, whose zoom is another one for the next song
        self.wish = if goal <= zooms.queue {
            Wish::Level(Level::Queue)
        } else if !has_lyrics && goal >= zooms.song {
            Wish::Level(Level::Song)
        } else {
            Wish::Free(goal.min(self.ceiling(zooms)))
        };
    }

    fn ceiling(&self, zooms: Zooms) -> f32 {
        if self.has_lyrics { zooms.lyrics + 0.4 } else { zooms.song }
    }

    fn goal(&self, zooms: Zooms) -> f32 {
        let level = match self.wish {
            Wish::Auto => Level::Lyrics,
            Wish::Level(level) => level,
            Wish::Free(zoom) => return zoom.min(self.ceiling(zooms)).max(zooms.queue),
        };
        match level {
            Level::Queue => zooms.queue,
            Level::Lyrics if self.has_lyrics => zooms.lyrics,
            Level::Song | Level::Lyrics => zooms.song,
        }
    }

    /// Whether anything still glides.
    pub fn step(&mut self, dt: f32, now: &Now, axis: &Axis, zooms: Zooms) -> bool {
        if self.followed.is_none() {
            self.open(self.wish, zooms);
        }
        // NaN becomes 0
        let dt = dt.max(0.0);
        self.has_lyrics = now.has_lyrics;

        let goal = self.goal(zooms);
        let share = share_of_way(2.6, dt);
        let mut moves = glide(&mut self.zoom, goal, share);
        if let Some(followed) = &mut self.followed {
            moves |= glide(&mut followed.queue, zooms.queue, share);
            moves |= glide(&mut followed.song, zooms.song, share);
            moves |= glide(&mut followed.lyrics, zooms.lyrics, share);
        }

        let time = if now.time.is_finite() { now.time } else { 0.0 };
        let behind = self.shown.filter(|shown| !now.is_dragged && (self.chased.is_some() || (time - shown).abs() >= JUMP));
        let mut left = behind.map_or(0.0, |shown| {
            moves = true;
            // the distance runs out and the song playing on is no part of it: chasing the time would stay behind
            let (moved, frame) = (time - self.chased.unwrap_or(shown), f64::from(dt));
            let played = if (-CORRECTION..=frame + CORRECTION).contains(&moved) { moved } else { moved.clamp(0.0, frame) };
            (shown + played - time) * (1.0 - f64::from(share_of_way(6.0, dt)))
        });
        if left.abs() * f64::from(self.points_per_second()) < UNSEEN {
            left = 0.0;
        }
        self.chased = (left != 0.0).then_some(time);
        self.shown = Some(time + left);

        if self.moved_at.is_some_and(|at| now.clock - at >= ROW_HOLD) {
            self.moved_at = None;
        }
        let place = axis.own_place();
        let is_held = std::mem::take(&mut self.is_held);
        self.row = Some(match self.row {
            Some(row) if is_held => row,
            Some(row) if self.moved_at.is_some() => axis.within_row_ends(row),
            Some(row) if row != place => {
                moves = true;
                let next = row + (place - row) * f64::from(share_of_way(5.0, dt));
                if (place - next).abs() * f64::from(self.points_per_second()) < UNSEEN { place } else { next }
            }
            _ => place,
        });
        moves
    }

    pub fn level(&self, zooms: Zooms) -> Level {
        let goal = self.goal(zooms);
        let away = |zoom: f32| (zoom - goal).abs();
        if away(zooms.queue) < away(zooms.song) {
            Level::Queue
        } else if away(zooms.lyrics) < away(zooms.song) {
            Level::Lyrics
        } else {
            Level::Song
        }
    }

    /// 0 on the queue level, 1 on the lyrics level.
    pub fn nearness(&self, zooms: Zooms) -> f32 {
        let Zooms { queue, lyrics, .. } = self.followed.unwrap_or(zooms);
        ((self.zoom - queue) / (lyrics - queue)).clamp(0.0, 1.0)
    }

    /// 0 up to the song level, 1 on the lyrics level.
    pub fn closeness(&self, zooms: Zooms) -> f32 {
        let Zooms { song, lyrics, .. } = self.followed.unwrap_or(zooms);
        ((self.zoom - song) / (lyrics - song)).clamp(0.0, 1.0)
    }

    pub fn far(&self, zooms: Zooms) -> f32 {
        let Zooms { queue, song, .. } = self.followed.unwrap_or(zooms);
        1.0 - smoothstep(0.0, 0.9, (self.zoom - queue) / (song - queue))
    }

    pub fn points_per_second(&self) -> f32 {
        self.zoom.exp()
    }

    fn bar_step(&self) -> f32 {
        if self.points_per_second() > 60.0 { 5.0 } else { 3.0 }
    }

    pub fn bar_width(&self) -> f32 {
        self.bar_step() - 1.4
    }

    /// The time at the playhead.
    pub fn shown(&self, now: &Now) -> f64 {
        self.shown.unwrap_or(now.time)
    }

    /// `playhead_x` before it is rounded: songs can begin millions of points away from it.
    fn playhead(&self, now: &Now, zooms: Zooms) -> f64 {
        let width = f64::from(now.width);
        let still = f64::from(now.playhead) * width;
        // the queue's zoom, not the shown one: with that one the playhead overshoots on its way to the song level
        let queue = f64::from(self.followed.unwrap_or(zooms).queue.exp());
        let moving = f64::from(now.margins[0]) + (self.shown(now) - self.row.unwrap_or(0.0)) * queue;
        let place = still + (moving - still) * f64::from(self.far(zooms));
        now.comes_from.map_or(place, |(from, share)| f64::from(from) + (place - f64::from(from)) * f64::from(share))
    }

    pub fn playhead_x(&self, now: &Now, zooms: Zooms) -> f32 {
        self.playhead(now, zooms) as f32
    }

    pub fn x_of(&self, time: f64, now: &Now, zooms: Zooms) -> f32 {
        (self.playhead(now, zooms) + (time - self.shown(now)) * f64::from(self.points_per_second())) as f32
    }

    pub fn time_at(&self, x: f32, now: &Now, zooms: Zooms) -> f64 {
        self.shown(now) + (f64::from(x) - self.playhead(now, zooms)) / f64::from(self.points_per_second())
    }

    /// How many seconds a moved row still stays where it is.
    pub fn row_rests(&self, clock: f64) -> Option<f64> {
        self.moved_at.map(|at| (ROW_HOLD - (clock - at)).max(0.0))
    }

    /// `points`: how far the covers were dragged to the right. 0 keeps a moved row where it is for longer.
    /// Where the covers cannot be touched it does nothing.
    pub fn move_row(&mut self, points: f32, at: f64, axis: &Axis) {
        if !points.is_finite() || axis.spans.is_empty() || (points == 0.0 && self.moved_at.is_none()) {
            return;
        }
        let Some(followed) = self.followed else { return };
        let far = self.far(followed);
        if far <= TOUCHABLE_FAR {
            return;
        }
        let row = self.row.unwrap_or_else(|| axis.own_place()) - f64::from(points / (followed.queue.exp() * far));
        self.row = Some(axis.within_row_ends(row));
        self.moved_at = Some(at);
    }

    /// The row stays where it is in the next step, even beyond its ends.
    pub fn hold_row(&mut self, at: f64, axis: &Axis) {
        self.is_held = true;
        // from beyond its ends it glides back at once, as it would jump otherwise
        let is_within = self.row.is_some_and(|row| axis.within_row_ends(row) == row);
        self.moved_at = self.moved_at.filter(|_| is_within).map(|_| at);
    }

    /// To be called when the current song changes, because the axis counts from its start.
    pub fn follow_song(&mut self, before: &Axis, after: &Axis) {
        let shared = shared(before, after);
        // how far a song has moved along the axis
        let way = |&(old, new): &(&Span, &Span)| new.start - old.start;
        let shown_way = self.shown.and_then(|shown| {
            let off = |song: &Span| (song.start - shown).max(shown - song.start - song.length).max(0.0);
            shared.iter().min_by(|a, b| off(a.0).total_cmp(&off(b.0))).map(way)
        });
        if let Some(row) = self.row {
            // a moved row stays with its left song; one point in, because a drag to a song may end a hair before it
            let zoom = self.followed.map_or(self.zoom, |followed| followed.queue);
            let left = row + f64::from((-zoom).exp());
            let left = before.spans.iter().rfind(|span| span.start <= left).or_else(|| before.spans.first());
            let held = self.moved_at.and_then(|_| shared.iter().find(|(old, _)| left == Some(*old)).map(way));
            if held.is_none() {
                self.moved_at = None;
            }
            // else the picture stays and the row glides to its own place
            self.row = Some(held.or(shown_way).map_or_else(|| after.own_place(), |way| row + way));
        }
        self.shown = self.shown.zip(shown_way).map(|(shown, way)| shown + way);
        self.chased = self.chased.zip(shown_way).map(|(time, way)| time + way);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar {
    pub x: f32,
    pub share: f32,
    pub is_played: bool,
    pub is_current: bool,
    pub is_known: bool,
}

/// The waveform of one song as it is drawn, on its way to what is known of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wave {
    /// One over the RMS at full height, unless nothing is known.
    gain: Option<f32>,
    /// How much of the way from what was known before the whole song came to the whole.
    risen: f32,
    is_whole: bool,
    /// On its way over a distance that would be seen as a jump.
    glides: bool,
}

impl Wave {
    pub fn new(envelope: Option<&Envelope>) -> Self {
        Self { gain: envelope.map(Self::goal), risen: 1.0, is_whole: envelope.is_some_and(Envelope::is_whole), glides: false }
    }

    fn goal(envelope: &Envelope) -> f32 {
        1.0 / envelope.reference()
    }

    /// Whether it needs the next frame at once. Small changes only use the frames that come anyway.
    ///
    /// `dt` is the time of a glide, `passed` all the time since the last frame.
    pub fn step(&mut self, envelope: Option<&Envelope>, dt: f32, passed: f32) -> bool {
        let Some(envelope) = envelope else {
            *self = Self::new(None);
            return false;
        };
        if envelope.is_whole() && !self.is_whole {
            self.risen = 0.0;
        }
        self.is_whole = envelope.is_whole();
        let goal = Self::goal(envelope);
        // a share of the goal, so that the end of the way is as near for a quiet song as for a loud one
        let mut gain = self.gain.map_or(1.0, |gain| gain / goal);
        self.glides |= self.risen < 1.0 || (gain - 1.0).abs() > JUMPS;
        let share = if self.glides { share_of_way(RISE, dt.max(0.0)) } else { share_of_way(DRIFT, passed.max(0.0)) };
        for value in [&mut gain, &mut self.risen] {
            *value += (1.0 - *value) * share;
            if (1.0 - *value).abs() < THERE {
                *value = 1.0;
            }
        }
        self.gain = Some(gain * goal);
        self.glides &= gain != 1.0 || self.risen != 1.0;
        self.glides
    }

    pub fn is_settled(&self) -> bool {
        self.risen == 1.0
    }

    /// The share of the height, 0 to 1.
    fn share(&self, envelope: &Envelope, from: f64, to: f64) -> Option<f32> {
        let gain = self.gain?;
        let share = |level: f32| (level * gain).min(1.0);
        let whole = share(envelope.level(from, to)?);
        if self.is_settled() {
            return Some(whole);
        }
        let before = envelope.level_before(from, to).map_or(0.0, share);
        Some(before + (whole - before) * self.risen)
    }
}

/// The heights of a song of so many `seconds` in `parts` equal parts, 0 to 100, as the timeline draws them at rest.
pub fn heights(envelope: &Envelope, seconds: f64, parts: usize) -> Vec<u8> {
    let wave = Wave::new(Some(envelope));
    let at = |part: usize| part as f64 * seconds / parts as f64;
    (0..parts).map(|part| (wave.share(envelope, at(part), at(part + 1)).unwrap_or(0.0) * 100.0).round() as u8).collect()
}

/// The bars between two `x`, for one song.
pub fn bars<'a>(
    span: &'a Span,
    wave: Option<(&'a Envelope, Wave)>,
    view: &View,
    now: &Now,
    zooms: Zooms,
    from: f32,
    to: f32,
    is_current: bool,
) -> impl Iterator<Item = Bar> + use<'a> {
    let per_second = f64::from(view.points_per_second());
    let (step, width) = (f64::from(view.bar_step()), f64::from(view.bar_width()));
    let shown = view.shown(now);
    // the bars are counted from the start of the song, so that they move with it
    let start = view.playhead(now, zooms) + (span.start - shown) * per_second;
    // two points stay free between songs
    let end = start + span.length * per_second - 2.0;
    let first = ((f64::from(from) - start) / step).ceil().max(0.0);
    let last = ((f64::from(to).min(end) - width - start) / step).floor();
    // false for NaN too, which the casts below would turn into 0
    let has_room = from < to && first <= last;
    let wave = wave.filter(|_| span.has_length);
    let places = if has_room { first as u64..last as u64 + 1 } else { 0..0 };
    places.map(move |bar| {
        let at = bar as f64 * step;
        let into = at / per_second;
        let share = wave.and_then(|(envelope, wave)| wave.share(envelope, into, into + step / per_second));
        Bar {
            x: (start + at) as f32,
            share: share.unwrap_or(0.0),
            is_played: span.start + into < shown,
            is_current,
            is_known: share.is_some(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::{value, Store};

    const WIDTH: f32 = 1440.0;
    const FRAME: f32 = 1.0 / 60.0;
    /// Without a padding.
    const MARGINS: [f32; 2] = [46.08; 2];

    /// Songs with the ids 1, 2, …; `current` counts from 0.
    fn axis(lengths: &[f64], current: usize) -> Axis {
        let songs: Vec<_> = lengths.iter().enumerate().map(|(i, &length)| (i, i as u64 + 1, length)).collect();
        Axis::new(&songs, current)
    }

    fn now(time: f64) -> Now {
        Now { time, clock: 0.0, is_dragged: false, has_lyrics: false, width: WIDTH, margins: MARGINS, playhead: 0.34, comes_from: None }
    }

    fn settle(view: &mut View, now: &Now, axis: &Axis, zooms: Zooms) {
        for _ in 0..600 {
            if !view.step(1.0 / 60.0, now, axis, zooms) {
                return;
            }
        }
        panic!("the view never came to rest");
    }

    /// A view that was opened with a wish and has come to rest.
    fn settled(wish: Wish, now: &Now, axis: &Axis) -> (View, Zooms) {
        let zooms = zooms(now.width, now.margins, axis, None);
        let mut view = View::default();
        view.open(wish, zooms);
        settle(&mut view, now, axis, zooms);
        (view, zooms)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.05
    }

    #[test]
    fn the_song_before_lies_left_of_zero() {
        let axis = axis(&[200.0; 3], 1);
        assert_eq!(axis.spans.iter().map(|s| s.start).collect::<Vec<_>>(), [-200.0, 0.0, 200.0]);
        assert_eq!(axis.ends(), (-200.0, 400.0));
        assert_eq!(axis.current, 1);
        let at = |time| axis.at(time).map(|(span, into)| (span.id, into));
        assert_eq!(at(-200.0), Some((1, 0.0)));
        assert_eq!(at(-0.5), Some((1, 199.5)));
        assert_eq!(at(0.0), Some((2, 0.0)));
        assert_eq!(at(400.0), Some((3, 200.0)));
        assert_eq!(at(400.1), None);
        assert_eq!(at(-200.1), None);
        assert_eq!(at(f64::NAN), None);
    }

    #[test]
    fn a_song_without_a_length_has_a_place_on_the_axis() {
        for bad in [0.0, f64::NAN, -5.0, f64::INFINITY] {
            let axis = axis(&[bad, bad, 200.0], 1);
            assert_eq!(axis.spans.iter().map(|s| (s.start, s.length, s.has_length)).collect::<Vec<_>>(), [
                (-180.0, 180.0, false),
                (0.0, 180.0, false),
                (180.0, 200.0, true)
            ]);
        }
        let finite = |z: Zooms| z.queue.is_finite() && z.song.is_finite() && z.lyrics.is_finite();
        let empty = Axis::new(&[], 0);
        assert_eq!(empty.ends(), (0.0, 0.0));
        assert_eq!(empty.at(0.0), None);
        for axis in [empty, axis(&[0.0, f64::NAN], 0), axis(&[1e300, 1e-300, 86_400.0], 0), axis(&[1e-300], 0), axis(&[200.0], 9)] {
            for width in [WIDTH, 0.0, f32::NAN] {
                for lyrics in [None, Some(300.0), Some(0.0), Some(f32::NAN), Some(f32::INFINITY)] {
                    let zooms = zooms(width, MARGINS, &axis, lyrics);
                    assert!(finite(zooms), "{zooms:?} for {axis:?}");
                }
                let now = Now { width: width.max(0.0), ..now(f64::NAN) };
                let (view, zooms) = settled(Wish::Auto, &now, &axis);
                for value in [view.points_per_second(), view.playhead_x(&now, zooms), view.nearness(zooms), view.far(zooms)] {
                    assert!(value.is_finite(), "{value} for {axis:?}");
                }
                assert!(view.time_at(700.0, &now, zooms).is_finite());
            }
        }
    }

    #[test]
    fn a_mix_does_not_shrink_the_queue() {
        let mut lengths = [200.0; 9];
        lengths[4] = 3600.0;
        assert_eq!(axis(&lengths, 1).nine(), 8.0 * 200.0 + 600.0);
        // the one before, the current one and the next seven
        assert_eq!(axis(&[100.0; 20], 5).nine(), 900.0);
        assert_eq!(axis(&[100.0; 20], 0).nine(), 800.0);
    }

    #[test]
    fn one_song_alone_still_has_three_levels() {
        for length in [1.0, 200.0, 3600.0, 86_400.0] {
            let zooms = zooms(WIDTH, MARGINS, &axis(&[length], 0), None);
            assert!(zooms.queue <= zooms.song - 0.635, "{zooms:?}");
            assert!(zooms.lyrics >= zooms.song + 0.1, "{zooms:?}");
        }
        let short = zooms(WIDTH, MARGINS, &axis(&[2.0], 0), None);
        assert_eq!(short.lyrics, short.song + 0.1);
        let usual = zooms(WIDTH, MARGINS, &axis(&[226.0], 0), None);
        assert_eq!(usual.lyrics, 235_f32.ln());
        assert_eq!(zooms(WIDTH, MARGINS, &axis(&[226.0], 0), Some(300.0)).lyrics, 300_f32.ln());
    }

    #[test]
    fn the_levels_show_what_the_spec_says() {
        let axis = axis(&[226.0, 226.0, 200.0, 210.0, 190.0, 240.0, 180.0, 230.0, 205.0], 1);
        let now = now(30.0);
        let (view, zooms) = settled(Wish::Level(Level::Song), &now, &axis);
        assert!(close(view.playhead_x(&now, zooms), 489.6));
        assert!(close(view.x_of(226.0, &now, zooms) - view.x_of(0.0, &now, zooms), 1152.0));

        let (view, zooms) = settled(Wish::Level(Level::Queue), &now, &axis);
        assert!(close(view.x_of(-226.0, &now, zooms), 46.08), "{}", view.x_of(-226.0, &now, zooms));
        assert!(close(view.x_of(axis.spans[8].start + 205.0, &now, zooms) - 46.08, 0.936 * WIDTH));
        // the songs stand still and the playhead moves
        let later = Now { time: 31.0, ..now };
        let mut view = view;
        let row_before = view.x_of(-226.0, &now, zooms);
        let head_before = view.playhead_x(&now, zooms);
        view.step(1.0 / 60.0, &later, &axis, zooms);
        assert!(close(view.x_of(-226.0, &later, zooms), row_before));
        assert!(close(view.playhead_x(&later, zooms) - head_before, view.points_per_second()));
    }

    #[test]
    fn the_song_level_stands_still_for_any_queue() {
        let mut long = [200.0; 9];
        long[1] = 3600.0;
        for (lengths, current) in [(vec![200.0], 0), (vec![200.0; 3], 1), (vec![3600.0], 0), (long.to_vec(), 1), (vec![2.0], 0)] {
            let axis = axis(&lengths, current);
            for has_lyrics in [false, true] {
                let mut view = View::default();
                let zooms = zooms(WIDTH, MARGINS, &axis, None);
                view.open(Wish::Level(Level::Song), zooms);
                let now = Now { has_lyrics, ..now(20.0) };
                settle(&mut view, &now, &axis, zooms);
                assert_eq!(view.far(zooms), 0.0, "{lengths:?}");
                assert!(close(view.playhead_x(&now, zooms), 489.6), "{lengths:?}");
                assert_eq!(view.level(zooms), Level::Song);
            }
        }
    }

    /// From a short song to a long one and back, as at a gapless change.
    #[test]
    fn the_playhead_does_not_move_when_the_next_song_has_another_length() {
        for (before, after) in [(200.0, 90.0), (90.0, 200.0), (3600.0, 30.0)] {
            let first = axis(&[before, after], 0);
            let second = axis(&[before, after], 1);
            let ended = now(before - 0.01);
            let (mut view, _) = settled(Wish::Level(Level::Song), &ended, &first);
            view.follow_song(&first, &second);
            let started = now(0.0);
            let zooms = zooms(WIDTH, MARGINS, &second, None);
            for _ in 0..600 {
                view.step(1.0 / 60.0, &started, &second, zooms);
                assert_eq!(view.far(zooms), 0.0, "{before} to {after}");
                assert!(close(view.playhead_x(&started, zooms), 489.6), "{before} to {after}");
            }
            assert!((view.points_per_second() - zooms.song.exp()).abs() < 1e-4);
        }
    }

    #[test]
    fn the_playhead_glides_between_queue_and_song() {
        let axis = axis(&[200.0; 9], 1);
        for time in [0.0, 100.0, 199.0] {
            let now = now(time);
            let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now, &axis);
            let at_queue = view.playhead_x(&now, zooms);
            assert!(close(at_queue, 46.08 + (200.0 + time as f32) * zooms.queue.exp()));
            assert_eq!(view.far(zooms), 1.0);
            let towards_song = 489.6 - at_queue;
            let mut last = at_queue;
            for i in 1..=100 {
                view.zoom = zooms.queue + (zooms.song - zooms.queue) * i as f32 / 100.0;
                let x = view.playhead_x(&now, zooms);
                assert!((x - last) * towards_song >= -0.01, "at {time} s the playhead turns back at step {i}: {last} to {x}");
                last = x;
            }
            assert!(close(last, 489.6));
        }
    }

    #[test]
    fn time_at_is_the_inverse_of_x_of() {
        let axis = axis(&[200.0; 3], 1);
        let now = Now { has_lyrics: true, ..now(50.0) };
        for level in [Level::Queue, Level::Song, Level::Lyrics] {
            let (view, zooms) = settled(Wish::Level(level), &now, &axis);
            assert_eq!(view.level(zooms), level);
            for x in [0.0, 46.0, 489.6, 700.0, 1440.0] {
                assert!(close(view.x_of(view.time_at(x, &now, zooms), &now, zooms), x), "{level:?} at {x}");
            }
            assert!(close(view.x_of(50.0, &now, zooms), view.playhead_x(&now, zooms)), "{level:?}");
        }
    }

    #[test]
    fn the_nearness_runs_from_queue_to_lyrics() {
        let axis = axis(&[200.0; 3], 1);
        let now = Now { has_lyrics: true, ..now(50.0) };
        for (level, nearness) in [(Level::Queue, 0.0), (Level::Lyrics, 1.0)] {
            let (view, zooms) = settled(Wish::Level(level), &now, &axis);
            assert!(close(view.nearness(zooms), nearness) && view.closeness(zooms) == nearness);
        }
        let (view, zooms) = settled(Wish::Level(Level::Song), &now, &axis);
        assert_eq!(view.closeness(zooms), 0.0);
        let expected = (zooms.song - zooms.queue) / (235_f32.ln() - zooms.queue);
        assert!(close(view.nearness(zooms), expected));
    }

    #[test]
    fn the_zoom_glides_at_the_same_speed_at_any_frame_rate() {
        let axis = axis(&[200.0; 3], 1);
        let now = now(50.0);
        let zooms = zooms(WIDTH, MARGINS, &axis, None);
        let after = |steps: usize, dt: f32| {
            let mut view = View::default();
            view.open(Wish::Level(Level::Queue), zooms);
            (0..steps).for_each(|_| {
                view.step(dt, &now, &axis, zooms);
            });
            (view.zoom - zooms.song) / (zooms.queue - zooms.song)
        };
        let fine = after(60, 1.0 / 60.0);
        assert!((fine - after(30, 1.0 / 30.0)).abs() < 0.01);
        assert!((fine - (1.0 - (-2.6_f32).exp())).abs() < 0.01, "{fine}");
        let long = after(1, 0.5);
        assert!((0.0..1.0).contains(&long), "{long}");
        assert_eq!(after(1, 1e9), 1.0);
        assert_eq!(after(1, f32::NAN), 0.0);
    }

    #[test]
    fn the_wheel_stops_at_the_song_without_lyrics() {
        let axis = axis(&[200.0; 3], 1);
        let zooms = zooms(WIDTH, MARGINS, &axis, None);
        for (has_lyrics, top) in [(false, zooms.song), (true, zooms.lyrics + 0.4)] {
            let now = Now { has_lyrics, ..now(50.0) };
            let mut view = View::default();
            view.open(Wish::Level(Level::Song), zooms);
            view.wheel(-100_000.0, zooms, has_lyrics);
            settle(&mut view, &now, &axis, zooms);
            assert!((view.points_per_second() - top.exp()).abs() < top.exp() * 0.002);
            view.wheel(100_000.0, zooms, has_lyrics);
            settle(&mut view, &now, &axis, zooms);
            assert!((view.points_per_second() - zooms.queue.exp()).abs() < zooms.queue.exp() * 0.002);
            assert_eq!(view.level(zooms), Level::Queue);
        }
        // one turn of 100 changes the goal by 0.35
        let mut view = View::default();
        view.open(Wish::Level(Level::Song), zooms);
        view.wheel(100.0, zooms, false);
        settle(&mut view, &now(50.0), &axis, zooms);
        assert!((view.points_per_second().ln() - (zooms.song - 0.35)).abs() < 0.001);
    }

    #[test]
    fn a_wheel_at_its_stop_stays_there_for_the_next_song() {
        let first = axis(&[200.0; 3], 1);
        for (delta, next) in [(-100_000.0, [200.0, 90.0, 200.0]), (100_000.0, [200.0, 500.0, 500.0])] {
            let (mut view, zooms) = settled(Wish::Auto, &now(50.0), &first);
            view.wheel(delta, zooms, false);
            let second = axis(&next, 1);
            let zooms = self::zooms(WIDTH, MARGINS, &second, None);
            settle(&mut view, &now(10.0), &second, zooms);
            let stop = if delta < 0.0 { zooms.song } else { zooms.queue };
            assert!((view.points_per_second().ln() - stop).abs() < 0.001, "{delta}: {}", view.points_per_second());
        }
    }

    #[test]
    fn a_wheel_that_does_not_turn_is_no_wish() {
        let axis = axis(&[200.0; 3], 1);
        let zooms = zooms(WIDTH, MARGINS, &axis, None);
        let mut view = View::default();
        view.open(Wish::Auto, zooms);
        view.wheel(0.0, zooms, false);
        view.wheel(f32::NAN, zooms, false);
        settle(&mut view, &Now { has_lyrics: true, ..now(50.0) }, &axis, zooms);
        assert_eq!(view.level(zooms), Level::Lyrics);
    }

    #[test]
    fn a_wish_for_lyrics_falls_back_to_the_song() {
        let axis = axis(&[200.0; 3], 1);
        let zooms = zooms(WIDTH, MARGINS, &axis, None);
        let with = Now { has_lyrics: true, ..now(50.0) };
        let mut view = View::default();
        view.open(Wish::Auto, zooms);
        view.wish(Wish::Level(Level::Lyrics));
        settle(&mut view, &now(50.0), &axis, zooms);
        assert_eq!(view.level(zooms), Level::Song);
        assert!((view.points_per_second().ln() - zooms.song).abs() < 0.001);
        settle(&mut view, &with, &axis, zooms);
        assert_eq!(view.level(zooms), Level::Lyrics);
        assert!((view.points_per_second() - 235.0).abs() < 0.5);
    }

    #[test]
    fn automatic_follows_the_lyrics_when_they_arrive() {
        let axis = axis(&[200.0; 3], 1);
        let zooms = zooms(WIDTH, MARGINS, &axis, None);
        let with = Now { has_lyrics: true, ..now(50.0) };
        let mut view = View::default();
        view.open(Wish::Auto, zooms);
        assert!((view.points_per_second().ln() - zooms.song).abs() < 0.001, "it opens at the song");
        settle(&mut view, &now(50.0), &axis, zooms);
        assert_eq!(view.level(zooms), Level::Song);
        settle(&mut view, &with, &axis, zooms);
        assert_eq!(view.level(zooms), Level::Lyrics);

        view.wish(Wish::Level(Level::Song));
        settle(&mut view, &with, &axis, zooms);
        assert_eq!(view.level(zooms), Level::Song);
    }

    #[test]
    fn a_seek_far_away_glides_and_a_small_step_does_not() {
        let axis = axis(&[200.0; 3], 1);
        let (mut view, zooms) = settled(Wish::Level(Level::Song), &now(50.0), &axis);
        // the time that the view shows at its playhead
        let shown = |view: &View, now: &Now| view.time_at(view.playhead_x(now, zooms), now, zooms);

        let near = now(51.4);
        assert!(!view.step(1.0 / 60.0, &near, &axis, zooms));
        assert!((shown(&view, &near) - 51.4).abs() < 1e-3);

        let far = now(150.0);
        assert!(view.step(1.0 / 60.0, &far, &axis, zooms));
        // the frame counts as a sixtieth of the song playing on
        let expected = 150.0 - (150.0 - 51.4 - 1.0 / 60.0) * (-0.1_f64).exp();
        assert!((shown(&view, &far) - expected).abs() < 1e-3, "{}", shown(&view, &far));
        settle(&mut view, &far, &axis, zooms);
        assert!((shown(&view, &far) - 150.0).abs() < 1e-3);

        let dragged = Now { is_dragged: true, ..now(-100.0) };
        view.step(1.0 / 60.0, &dragged, &axis, zooms);
        assert!((shown(&view, &dragged) + 100.0).abs() < 1e-3);
    }

    /// A frame of a playing song: the second it has reached and the second shown.
    fn play(view: &mut View, time: &mut f64, dt: f32, axis: &Axis, zooms: Zooms) -> (f64, bool) {
        *time += f64::from(dt);
        let moves = view.step(dt, &Now { has_lyrics: true, ..now(*time) }, axis, zooms);
        (view.shown.expect("a shown time"), moves)
    }

    #[test]
    fn a_far_seek_runs_out_on_the_playing_song() {
        let axis = axis(&[200.0; 3], 1);
        for fps in [60.0, 30.0] {
            for level in [Level::Song, Level::Lyrics] {
                for (from, to) in [(50.0, 150.0), (150.0, 50.0), (50.0, 51.6)] {
                    let case = format!("{level:?} from {from} to {to} at {fps}");
                    let start = Now { has_lyrics: true, ..now(from) };
                    let (mut view, zooms) = settled(Wish::Level(level), &start, &axis);
                    // a quarter of a point, the most that the last step may add
                    let unseen = 0.26 / f64::from(view.points_per_second());
                    let dt = 1.0 / fps as f32;
                    let mut time = to;
                    let mut lag = from - to;
                    let mut way = f64::INFINITY;
                    let mut frames = 0;
                    loop {
                        let (shown, moves) = play(&mut view, &mut time, dt, &axis, zooms);
                        let left = shown - time;
                        let gone = (lag - left).abs();
                        assert!(left * lag >= 0.0 && left.abs() <= lag.abs(), "{case}: {lag} to {left}");
                        assert!(gone <= way + unseen, "{case}: a step of {gone} after one of {way}");
                        (lag, way) = (left, gone);
                        frames += 1;
                        assert!(frames < 600, "{case}: still {lag} s away");
                        if !moves {
                            break;
                        }
                    }
                    assert_eq!(lag, 0.0, "{case}");
                    for _ in 0..30 {
                        let (shown, moves) = play(&mut view, &mut time, dt, &axis, zooms);
                        assert_eq!((shown, moves), (time, false), "{case}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_seek_in_the_middle_of_a_glide_goes_on_from_the_place_shown() {
        let axis = axis(&[200.0; 3], 1);
        let dt = 1.0 / 60.0;
        // far, near, back and a little back
        for second in [190.0_f64, 0.4, -100.0, -0.4] {
            let start = Now { has_lyrics: true, ..now(50.0) };
            let (mut view, zooms) = settled(Wish::Level(Level::Lyrics), &start, &axis);
            let mut time = 150.0;
            let mut shown = 50.0;
            for _ in 0..10 {
                shown = play(&mut view, &mut time, dt, &axis, zooms).0;
            }
            time = if second.abs() < 1.0 { time + second } else { second };
            let distance = (time - shown).abs();
            let next = play(&mut view, &mut time, dt, &axis, zooms).0;
            let most = distance * (1.0 - (-0.1_f64).exp()) + 2.0 * f64::from(dt);
            assert!((next - shown).abs() <= most, "{second}: {shown} to {next}");
        }
    }

    #[test]
    fn a_position_that_is_corrected_now_and_then_does_not_keep_the_view_gliding() {
        let axis = axis(&[200.0; 3], 1);
        let start = Now { has_lyrics: true, ..now(50.0) };
        let (mut view, zooms) = settled(Wish::Level(Level::Lyrics), &start, &axis);
        let dt = 1.0 / 60.0;
        let mut time = 150.0;
        let frames = (0..600).take_while(|i| {
            time += if i % 2 == 0 { 0.004 } else { -0.004 };
            play(&mut view, &mut time, dt, &axis, zooms).1
        });
        assert!(frames.count() < 180);
    }

    /// The x of the left end of a song.
    fn left_of(view: &View, axis: &Axis, id: u64, now: &Now, zooms: Zooms) -> f32 {
        view.x_of(axis.spans.iter().find(|s| s.id == id).expect("the song").start, now, zooms)
    }

    fn queue(ids: &[u64], current: usize) -> Axis {
        let songs: Vec<_> = ids.iter().map(|&id| (id as usize, id, 100.0 + id as f64)).collect();
        Axis::new(&songs, current)
    }

    #[test]
    fn the_row_keeps_its_song_when_the_queue_advances() {
        let before = queue(&[1, 2, 3, 4, 5, 6], 1);
        let after = queue(&[2, 3, 4, 5, 6], 1);
        let now = now(10.0);
        let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now, &before);
        let start = left_of(&view, &before, 1, &now, zooms);
        let fourth = left_of(&view, &before, 4, &now, zooms) - start;
        view.move_row(-fourth, 0.0, &before);
        assert!(close(left_of(&view, &before, 4, &now, zooms), start));

        view.follow_song(&before, &after);
        view.step(1.0 / 60.0, &now, &after, zooms);
        assert!(close(left_of(&view, &after, 4, &now, zooms), start));

        // the song at the left end is gone: the picture stays and the row glides to its own place
        let without = queue(&[2, 3, 5, 6], 1);
        let third = left_of(&view, &after, 3, &now, zooms);
        view.follow_song(&after, &without);
        assert!(close(left_of(&view, &without, 3, &now, zooms), third));
        assert!(view.step(1.0 / 60.0, &now, &without, zooms));
        let zooms = self::zooms(WIDTH, MARGINS, &without, None);
        settle(&mut view, &now, &without, zooms);
        assert!(close(left_of(&view, &without, 2, &now, zooms), 46.08));
    }

    #[test]
    fn a_click_far_ahead_on_a_moved_row_does_not_jump() {
        let all: Vec<u64> = (1..=40).collect();
        // song 2 plays and song 20 stands at the left end; a click on song 22, and one on song 20
        for clicked in [22, 20] {
            let before = queue(&all, 1);
            let after = queue(&all[clicked - 2..], 1);
            let visible = &all[clicked - 2..clicked + 7];
            let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now(10.0), &before);
            let places = |view: &View, axis: &Axis, now: &Now, zooms: Zooms| {
                visible.iter().map(|&id| left_of(view, axis, id, now, zooms)).collect::<Vec<_>>()
            };
            let drag = left_of(&view, &before, 20, &now(10.0), zooms) - left_of(&view, &before, 1, &now(10.0), zooms);
            view.move_row(-drag, 0.0, &before);
            assert!(close(left_of(&view, &before, 20, &now(10.0), zooms), 46.08));
            let mut last = places(&view, &before, &now(10.0), zooms);

            view.follow_song(&before, &after);
            let is = places(&view, &after, &now(0.0), zooms);
            assert!(last.iter().zip(&is).all(|(a, b)| close(*a, *b)), "{clicked}: {last:?} to {is:?}");
            last = is;

            let zooms = self::zooms(WIDTH, MARGINS, &after, None);
            let way = (last[0] - 46.08).abs();
            // within the four seconds of the drag, then after them
            for clock in [1.0, 10.0] {
                for frame in 0.. {
                    let now = Now { clock, ..now(f64::from(frame) / 60.0) };
                    let moves = view.step(1.0 / 60.0, &now, &after, zooms);
                    let is = places(&view, &after, &now, zooms);
                    assert!(last.iter().zip(&is).all(|(a, b)| (a - b).abs() < way * 0.2), "{clicked}, {clock}: {last:?} to {is:?}");
                    last = is;
                    assert!(frame < 600, "{clicked}");
                    if !moves {
                        break;
                    }
                }
                // a row whose left song went with the click counts as not moved and goes home at once;
                // one that still has it stays for its four seconds
                let home = if clicked == 22 || clock > 4.0 { 0 } else { 1 };
                assert!((last[home] - 46.08).abs() < 0.5, "{clicked}, {clock}: {last:?}");
            }
        }
    }

    #[test]
    fn a_row_at_its_own_place_glides_on_by_one_song() {
        let before = queue(&[1, 2, 3, 4], 1);
        let after = queue(&[2, 3, 4, 5], 1);
        let end = now(101.9);
        let (mut view, _) = settled(Wish::Level(Level::Queue), &end, &before);
        let zooms = zooms(WIDTH, MARGINS, &before, None);
        let was = left_of(&view, &before, 3, &end, zooms);

        view.follow_song(&before, &after);
        let start = now(0.0);
        assert!(close(left_of(&view, &after, 3, &start, zooms), was), "nothing jumps");
        assert!(view.step(1.0 / 60.0, &start, &after, zooms));
        let moved = was - left_of(&view, &after, 3, &start, zooms);
        let way = 101.0 * zooms.queue.exp();
        assert!(moved > 0.0 && moved < way * 0.1, "{moved} of {way}");
        let zooms = self::zooms(WIDTH, MARGINS, &after, None);
        settle(&mut view, &start, &after, zooms);
        assert!(close(left_of(&view, &after, 2, &start, zooms), 46.08));
    }

    #[test]
    fn a_jump_over_several_songs_glides() {
        let all: Vec<u64> = (1..=14).collect();
        // five songs ahead of song 3, and three back from song 8
        for (old, new) in [(3, 8), (8, 5)] {
            let before = queue(&all[old - 2..], 1);
            let after = queue(&all[new - 2..], 1);
            let shared: Vec<u64> = all[old.max(new) - 2..].to_vec();
            let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now(10.0), &before);
            let places = |view: &View, axis: &Axis, now: &Now, zooms: Zooms| {
                let head = view.playhead_x(now, zooms);
                shared.iter().map(|&id| left_of(view, axis, id, now, zooms)).chain([head]).collect::<Vec<_>>()
            };
            let was = places(&view, &before, &now(10.0), zooms);

            view.follow_song(&before, &after);
            let mut time = 0.0;
            let mut last = places(&view, &after, &now(time), zooms);
            assert!(was.iter().zip(&last).all(|(a, b)| close(*a, *b)), "{old} to {new}: {was:?} to {last:?}");

            let zooms = self::zooms(WIDTH, MARGINS, &after, None);
            // the row travels the songs between the old and the new place
            let way = (old.min(new)..old.max(new)).map(|id| 99 + id).sum::<usize>() as f32 * zooms.queue.exp();
            for frame in 0.. {
                let (_, moves) = play(&mut view, &mut time, 1.0 / 60.0, &after, zooms);
                let is = places(&view, &after, &now(time), zooms);
                assert!(last.iter().zip(&is).all(|(a, b)| (a - b).abs() < way * 0.2), "{old} to {new}, frame {frame}: {last:?} to {is:?}");
                last = is;
                assert!(frame < 600, "{old} to {new}");
                // the playhead goes on with the song
                if !moves {
                    break;
                }
            }
            assert!(close(left_of(&view, &after, new as u64 - 1, &now(time), zooms), 46.08), "{old} to {new}");
        }
    }

    #[test]
    fn the_way_is_measured_by_the_shared_song_nearest_to_the_place_shown() {
        let before = queue(&[1, 2, 3, 4, 5], 3);
        // song 4, which is shown, is gone; its neighbour and a song far from it are not
        let after = queue(&[5, 9, 1], 1);
        let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now(10.0), &before);
        let was = left_of(&view, &before, 5, &now(10.0), zooms);
        view.follow_song(&before, &after);
        assert!(close(left_of(&view, &after, 5, &now(0.0), zooms), was));
    }

    #[test]
    fn a_new_queue_is_shown_at_once() {
        let before = queue(&[1, 2, 3], 1);
        let after = queue(&[7, 8, 9], 1);
        let (mut view, _) = settled(Wish::Level(Level::Queue), &now(90.0), &before);
        view.move_row(-50.0, 0.0, &before);
        view.follow_song(&before, &after);
        let start = now(3.0);
        let zooms = zooms(WIDTH, MARGINS, &after, None);
        view.step(1.0 / 60.0, &start, &after, zooms);
        let shown = view.time_at(view.playhead_x(&start, zooms), &start, zooms);
        assert!((shown - 3.0).abs() < 1e-3, "{shown}");
        assert!(close(left_of(&view, &after, 7, &start, zooms), view.x_of(-107.0, &start, zooms)));
        assert!((view.time_at(46.08, &start, zooms) + 107.0).abs() < 0.5);
    }

    #[test]
    fn the_row_cannot_leave_the_queue() {
        let axis = axis(&[200.0; 20], 5);
        let now = now(10.0);
        let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now, &axis);
        view.move_row(1e9, 1.0, &axis);
        assert!(close(view.x_of(axis.spans[0].start, &now, zooms), 46.08));
        view.move_row(-1e9, 2.0, &axis);
        assert!(close(view.x_of(axis.spans[19].start, &now, zooms), 46.08));
        view.move_row(f32::NAN, 3.0, &axis);
        assert!(close(view.x_of(axis.spans[19].start, &now, zooms), 46.08));
        view.move_row(1.0, 3.0, &Axis::default());
        assert!(view.x_of(0.0, &now, zooms).is_finite());

        // songs behind the row are removed
        let shorter = self::axis(&[200.0; 8], 5);
        view.step(1.0 / 60.0, &now, &shorter, zooms);
        assert!(close(view.x_of(shorter.spans[7].start, &now, zooms), 46.08));
    }

    #[test]
    fn a_moved_row_stays_for_four_seconds_and_glides_back() {
        let axis = axis(&[200.0; 20], 5);
        let at = |clock| Now { clock, ..now(10.0) };
        let (mut view, zooms) = settled(Wish::Level(Level::Queue), &at(0.0), &axis);
        let own = view.x_of(0.0, &at(0.0), zooms);
        view.move_row(-300.0, 100.0, &axis);
        let dragged = own - 300.0;
        assert!(!view.step(1.0 / 60.0, &at(103.9), &axis, zooms));
        assert!(close(view.x_of(0.0, &at(103.9), zooms), dragged));
        // the pointer moves over it
        view.move_row(0.0, 103.9, &axis);
        assert!(!view.step(1.0 / 60.0, &at(107.8), &axis, zooms));
        assert!(close(view.x_of(0.0, &at(107.8), zooms), dragged));
        assert!(view.step(0.2, &at(108.0), &axis, zooms));
        let expected = dragged + 300.0 * (1.0 - (-1.0_f32).exp());
        assert!(close(view.x_of(0.0, &at(108.0), zooms), expected), "{}", view.x_of(0.0, &at(108.0), zooms));
        settle(&mut view, &at(108.0), &axis, zooms);
        assert!(close(view.x_of(0.0, &at(108.0), zooms), own));
    }

    /// The entries `places` of a queue: the index is the place in `ids`, `current` a place in `places`.
    fn entries(ids: &[u64], places: &[usize], current: usize) -> Axis {
        let songs: Vec<_> = places.iter().map(|&i| (i, ids[i], 200.0)).collect();
        Axis::new(&songs, current)
    }

    fn x_at(view: &View, axis: &Axis, index: usize, now: &Now, zooms: Zooms) -> f32 {
        view.x_of(axis.spans.iter().find(|s| s.index == index).expect("the entry").start, now, zooms)
    }

    /// `pairs`: the index of an entry before and after.
    fn assert_still(case: &str, view: &mut View, before: &Axis, after: &Axis, pairs: &[(usize, usize)], now: &Now, zooms: Zooms) {
        let was: Vec<_> = pairs.iter().map(|&(i, _)| x_at(view, before, i, now, zooms)).collect();
        view.follow_song(before, after);
        let is: Vec<_> = pairs.iter().map(|&(_, i)| x_at(view, after, i, now, zooms)).collect();
        assert!(was.iter().zip(&is).all(|(a, b)| (a - b).abs() < 0.1), "{case}: {was:?} to {is:?}");
    }

    #[test]
    fn a_click_on_another_copy_of_the_song_does_not_jump() {
        let ids = [1, 2, 3, 4, 2, 6, 7, 8, 9, 10, 11];
        let all: Vec<_> = (0..ids.len()).collect();
        let before = entries(&ids, &all, 1);
        let after = entries(&ids, &all[3..], 1);
        for level in [Level::Queue, Level::Song] {
            let (mut view, zooms) = settled(Wish::Level(level), &now(10.0), &before);
            let shared: Vec<_> = (3..=10).map(|i| (i, i)).collect();
            assert_still(&format!("{level:?}"), &mut view, &before, &after, &shared, &now(10.0), zooms);
        }
    }

    #[test]
    fn a_moved_row_does_not_go_to_a_copy_of_its_song() {
        let ids = [1, 2, 3, 4, 1, 6, 7, 8, 9, 10, 11];
        let all: Vec<_> = (0..ids.len()).collect();
        let before = entries(&ids, &all, 1);
        let after = entries(&ids, &all[1..], 1);
        let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now(10.0), &before);
        view.move_row(-20.0, 0.0, &before);
        let shared: Vec<_> = (1..=10).map(|i| (i, i)).collect();
        assert_still("advance", &mut view, &before, &after, &shared, &now(10.0), zooms);
    }

    #[test]
    fn a_song_removed_before_the_current_one_moves_nothing() {
        let cases: [(&str, &[u64], usize, usize); 5] = [
            ("the next one is the same", &[9, 1, 2, 2, 3, 4], 1, 2),
            ("two of the same end the queue", &[9, 2, 2], 1, 2),
            ("only one song", &[2, 2, 2, 2, 2, 2], 1, 3),
            ("two are removed and two songs alternate", &[8, 9, 1, 2, 1, 2, 1, 2], 2, 3),
            ("nothing is repeated", &[9, 1, 2, 3, 4], 1, 2),
        ];
        for (case, ids, removed, current) in cases {
            let before = entries(ids, &(current - 1..ids.len()).collect::<Vec<_>>(), 1);
            let left = &ids[removed..];
            let first = current - removed;
            let after = entries(left, &(first.saturating_sub(1)..left.len()).collect::<Vec<_>>(), first.min(1));
            let pairs: Vec<_> = (current..ids.len()).map(|i| (i, i - removed)).collect();
            for level in [Level::Queue, Level::Song] {
                for drag in [0.0, -20.0] {
                    let (mut view, zooms) = settled(Wish::Level(level), &now(10.0), &before);
                    view.move_row(drag, 0.0, &before);
                    assert_still(&format!("{case}, {level:?}, {drag}"), &mut view, &before, &after, &pairs, &now(10.0), zooms);
                }
            }
        }
    }

    /// Only the entries behind the removed one get another index, and with shuffle they are everywhere.
    #[test]
    fn a_song_removed_from_a_shuffled_queue_does_not_move_the_ones_before_it() {
        let ids = [1, 2, 3, 4, 5, 6, 7, 8, 8, 8];
        let before = entries(&ids, &[8, 9, 7, 6, 0, 1, 2, 3, 4, 5], 1);
        // entry 6 is removed
        let after = entries(&[1, 2, 3, 4, 5, 6, 8, 8, 8], &[7, 8, 6, 0, 1, 2, 3, 4, 5], 1);
        let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now(10.0), &before);
        assert_still("shuffled", &mut view, &before, &after, &[(8, 7), (9, 8), (7, 6)], &now(10.0), zooms);
    }

    #[test]
    fn a_song_moved_from_before_the_current_one_to_far_behind_it_moves_nothing_between() {
        let ids: Vec<u64> = (0..30).collect();
        let mut moved = ids.clone();
        let song = moved.remove(2);
        moved.insert(8, song);
        let before = entries(&ids, &(4..30).collect::<Vec<_>>(), 1);
        let after = entries(&moved, &(3..30).collect::<Vec<_>>(), 1);
        let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now(10.0), &before);
        assert_still("moved", &mut view, &before, &after, &[(4, 3), (5, 4), (6, 5), (7, 6), (8, 7)], &now(10.0), zooms);
    }

    /// A queue of songs of different lengths, as far as its axis shows it.
    fn axis_of(ids: &[u64], current: usize) -> Axis {
        let first = current.saturating_sub(1);
        let songs: Vec<_> = ids.iter().enumerate().skip(first).map(|(i, &id)| (i, id, 100.0 + (id * id * 7) as f64)).collect();
        Axis::new(&songs, current - first)
    }

    /// How far the view moves along the axis while it shows the current song, and how far that song does,
    /// if it is still on the axis.
    fn ways(before: &Axis, after: &Axis) -> (Option<f64>, Option<f64>) {
        let mut view = View { shown: Some(10.0), ..View::default() };
        view.follow_song(before, after);
        let id = before.spans[before.current].id;
        let own = after.spans.iter().find(|span| span.id == id).map(|span| span.start);
        (view.shown.map(|shown| shown - 10.0), own)
    }

    #[test]
    fn a_sorted_queue_is_followed_by_the_song_shown() {
        let (way, own) = ways(&axis_of(&[1, 2, 3, 4], 2), &axis_of(&[3, 2, 1, 4], 1));
        assert_eq!(way, own);
    }

    #[test]
    fn a_replaced_queue_that_agrees_in_one_place_is_followed_by_the_song_shown() {
        let (way, own) = ways(&axis_of(&[1, 2, 3], 1), &axis_of(&[4, 5, 3, 1, 2, 6], 3));
        assert_eq!(way, own);
    }

    #[test]
    fn a_queue_of_different_songs_is_followed_in_every_order() {
        for order in 0..5_usize.pow(5) {
            let ids: Vec<u64> = (0..5).map(|i| (order / 5_usize.pow(i) % 5) as u64 + 1).collect();
            if (1..=5).any(|id| !ids.contains(&id)) {
                continue;
            }
            for (old, new) in (0..5).flat_map(|old| (0..5).map(move |new| (old, new))) {
                let (way, own) = ways(&axis_of(&[1, 2, 3, 4, 5], old), &axis_of(&ids, new));
                assert!(own.is_none() || way == own, "{ids:?} from {old} to {new}: {way:?} for {own:?}");
            }
        }
    }

    /// Every queue of up to seven places with two songs: each removal, and each click on another entry.
    #[test]
    fn no_queue_of_two_songs_jumps() {
        let axis_of = |ids: &[u64], current: usize| {
            let first = current.saturating_sub(1);
            entries(ids, &(first..ids.len()).collect::<Vec<_>>(), current - first)
        };
        for (len, bits) in (2..=7).flat_map(|len| (0..1_u32 << len).map(move |bits| (len, bits))) {
            let ids: Vec<u64> = (0..len).map(|i| u64::from(bits >> i & 1)).collect();
            for (current, other) in (0..len).flat_map(|i| (0..len).map(move |j| (i, j))).filter(|(i, j)| i != j) {
                let before = axis_of(&ids, current);
                let way = |after: &Axis| {
                    let mut view = View { shown: Some(10.0), ..View::default() };
                    view.follow_song(&before, after);
                    view.shown.expect("a shown time") - 10.0
                };
                let mut left = ids.clone();
                left.remove(other);
                let removed = way(&axis_of(&left, current - usize::from(other < current)));
                assert_eq!(removed, 0.0, "{ids:?} at {current} without {other}");
                if other + 1 >= current {
                    let expected = (current as f64 - other as f64) * 200.0;
                    assert_eq!(way(&axis_of(&ids, other)), expected, "{ids:?} from {current} to {other}");
                }
            }
        }
    }

    #[test]
    fn a_removed_song_at_the_left_end_is_not_replaced_by_its_copy() {
        let before = entries(&[1, 5, 5, 6, 7], &[1, 2, 3, 4], 1);
        let after = entries(&[1, 5, 6, 7], &[0, 1, 2, 3], 1);
        let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now(10.0), &before);
        view.move_row(-20.0, 0.0, &before);
        assert_still("removed", &mut view, &before, &after, &[(2, 1), (3, 2), (4, 3)], &now(10.0), zooms);
        assert!(view.moved_at.is_none());
    }

    /// The axis ends before the queue does, so that every change of song brings new entries at its end.
    #[test]
    fn a_long_queue_of_repeated_songs_does_not_jump() {
        for (period, clicked) in [(1, 2), (1, 30), (100, 101), (155, 10)] {
            let ids: Vec<u64> = (0..400).map(|i| i % period).collect();
            let before = entries(&ids, &(0..152).collect::<Vec<_>>(), 1);
            let after = entries(&ids, &(clicked - 1..clicked + 151).collect::<Vec<_>>(), 1);
            let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now(10.0), &before);
            let shared: Vec<_> = (clicked - 1..152).map(|i| (i, i)).collect();
            assert_still(&format!("{period}, {clicked}"), &mut view, &before, &after, &shared, &now(10.0), zooms);
        }
    }

    #[test]
    fn without_any_entry_in_its_place_the_nearest_copy_counts() {
        let before = entries(&[1, 2, 3], &[0, 1, 2], 1);
        let after = entries(&[9, 9, 9, 9, 9, 9, 2, 9, 9, 2], &[5, 6, 7, 8, 9], 0);
        let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now(10.0), &before);
        assert_still("other queue", &mut view, &before, &after, &[(1, 6)], &now(10.0), zooms);
    }

    #[test]
    fn the_covers_follow_the_pointer_wherever_they_can_be_touched() {
        let axis = axis(&[200.0; 20], 5);
        let now = now(100.0);
        for (turn, is_touchable) in [(0.0, true), (50.0, true), (100.0, true), (200.0, true), (250.0, true), (300.0, false)] {
            let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now, &axis);
            view.wheel(-turn, zooms, false);
            settle(&mut view, &now, &axis, zooms);
            assert_eq!(view.far(zooms) > TOUCHABLE_FAR, is_touchable, "{turn}");
            for points in [100.0, -100.0] {
                let was = view.x_of(400.0, &now, zooms);
                view.move_row(points, 0.0, &axis);
                assert!(close(view.x_of(400.0, &now, zooms) - was, if is_touchable { points } else { 0.0 }), "{turn}: {was} to {}", view.x_of(400.0, &now, zooms));
            }
        }
    }

    #[test]
    fn a_drag_where_the_row_is_not_seen_does_not_move_it() {
        let axis = axis(&[200.0; 20], 5);
        let (mut view, zooms) = settled(Wish::Level(Level::Song), &now(100.0), &axis);
        view.move_row(-100.0, 0.0, &axis);
        view.wish(Wish::Level(Level::Queue));
        settle(&mut view, &now(100.0), &axis, zooms);
        assert!(close(view.x_of(-200.0, &now(100.0), zooms), 46.08));
    }

    #[test]
    fn a_row_a_hair_before_a_song_holds_it_at_every_zoom() {
        let before = queue(&[1, 2, 3, 4, 5, 6, 7, 8, 9], 1);
        let after = queue(&[4, 5, 6, 7, 8, 9], 1);
        let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now(10.0), &before);
        let way = left_of(&view, &before, 4, &now(10.0), zooms) - 46.08;
        view.move_row(0.7 - way, 0.0, &before);
        view.wheel(-200.0, zooms, false);
        settle(&mut view, &now(10.0), &before, zooms);
        view.follow_song(&before, &after);
        assert!(view.moved_at.is_some());
    }

    #[test]
    fn the_width_of_a_bar_goes_by_the_zoom() {
        let axis = axis(&[200.0; 3], 1);
        for (level, width) in [(Level::Song, 1.6), (Level::Lyrics, 3.6)] {
            let (view, _) = settled(Wish::Level(level), &Now { has_lyrics: true, ..now(5.0) }, &axis);
            assert!(close(view.bar_width(), width), "{level:?}");
        }
    }

    #[test]
    fn a_pointer_over_a_row_that_was_not_moved_does_not_hold_it() {
        let before = queue(&[1, 2, 3, 4], 1);
        let after = queue(&[2, 3, 4, 5], 1);
        let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now(101.9), &before);
        view.move_row(0.0, 0.0, &before);
        view.follow_song(&before, &after);
        assert!(view.step(1.0 / 60.0, &now(0.0), &after, zooms));
    }

    #[test]
    fn opening_forgets_where_the_view_was() {
        let axis = axis(&[200.0; 20], 5);
        let (mut view, zooms) = settled(Wish::Level(Level::Queue), &now(10.0), &axis);
        view.move_row(-300.0, 0.0, &axis);
        view.open(Wish::Level(Level::Queue), zooms);
        let now = now(150.0);
        view.step(1.0 / 60.0, &now, &axis, zooms);
        let shown = view.time_at(view.playhead_x(&now, zooms), &now, zooms);
        assert!((shown - 150.0).abs() < 1e-3);
        assert!((view.points_per_second().ln() - zooms.song).abs() < 0.1);
        settle(&mut view, &now, &axis, zooms);
        assert!(close(view.x_of(-200.0, &now, zooms), 46.08));
    }

    #[test]
    fn bars_know_played_and_unknown() {
        let axis = axis(&[200.0], 0);
        let now = now(5.0);
        let zooms = zooms(WIDTH, MARGINS, &axis, None);
        let mut envelope = Envelope::default();
        envelope.put(0.0, &[128; 1000]);
        for level in [Level::Song, Level::Lyrics] {
            let (view, _) = settled(Wish::Level(level), &Now { has_lyrics: true, ..now }, &axis);
            let (from, to) = (100.0, 1300.0);
            let wave = Wave::new(Some(&envelope));
            let bars: Vec<Bar> = bars(&axis.spans[0], Some((&envelope, wave)), &view, &now, zooms, from, to, true).collect();
            let step = if level == Level::Lyrics { 5.0 } else { 3.0 };
            assert!(!bars.is_empty() && bars.len() as f32 <= (to - from) / 3.0 + 2.0);
            assert!(bars.windows(2).all(|pair| close(pair[1].x - pair[0].x, step)), "{level:?}");
            for bar in &bars {
                assert!(bar.x >= from && bar.x + step - 1.4 <= to, "{bar:?}");
                assert!(bar.is_current);
                let time = view.time_at(bar.x, &now, zooms);
                let end = view.time_at(bar.x + step, &now, zooms);
                if time < 4.99 {
                    assert!(bar.is_played, "{bar:?} at {time}");
                } else if time > 5.01 {
                    assert!(!bar.is_played, "{bar:?} at {time}");
                }
                if time > 10.01 {
                    assert!(!bar.is_known && bar.share == 0.0, "{bar:?} at {time}");
                } else if end < 9.99 {
                    assert!(bar.is_known && close(bar.share, 1.0), "{bar:?} at {time}");
                }
            }
        }
        let (view, _) = settled(Wish::Level(Level::Song), &now, &axis);
        let unknown: Vec<Bar> = bars(&axis.spans[0], None, &view, &now, zooms, 0.0, WIDTH, false).collect();
        assert!(!unknown.is_empty() && unknown.iter().all(|b| !b.is_known && !b.is_current));
    }

    #[test]
    fn bars_stay_on_their_song() {
        let axis = axis(&[200.0; 3], 1);
        let zooms = zooms(WIDTH, MARGINS, &axis, None);
        let (mut view, _) = settled(Wish::Level(Level::Song), &now(5.0), &axis);
        // the whole of the song before, in a window that begins far left of it
        let of = |view: &View, now: &Now| bars(&axis.spans[0], None, view, now, zooms, -5000.0, 5000.0, false).collect::<Vec<_>>();
        let was = of(&view, &now(5.0));
        let (start, end) = (view.x_of(-200.0, &now(5.0), zooms), view.x_of(0.0, &now(5.0), zooms));
        assert!(close(was[0].x, start));
        // two points are left between songs
        assert!(was.last().expect("bars").x + 1.6 <= end - 2.0 + 0.01);
        view.step(1.0 / 60.0, &now(5.1), &axis, zooms);
        let is = of(&view, &now(5.1));
        assert_eq!(is.len(), was.len());
        let moved = 0.1 * view.points_per_second();
        assert!(was.iter().zip(&is).all(|(a, b)| close(a.x - b.x, moved)));
    }

    #[test]
    fn a_song_without_a_length_has_no_bars_that_are_known() {
        let axis = axis(&[0.0], 0);
        let now = now(5.0);
        let mut envelope = Envelope::default();
        envelope.put(0.0, &[128; 1000]);
        let (view, zooms) = settled(Wish::Level(Level::Song), &now, &axis);
        let wave = Wave::new(Some(&envelope));
        let bars: Vec<Bar> = bars(&axis.spans[0], Some((&envelope, wave)), &view, &now, zooms, 0.0, WIDTH, true).collect();
        assert!(!bars.is_empty() && bars.iter().all(|b| !b.is_known));
    }

    /// A song of 100 seconds of which ten quiet ones were heard, and then all of it is there.
    fn arriving() -> (Store, Wave) {
        let mut store = Store::default();
        store.put(7, 0.0, &[value(0.05); 1000]);
        let wave = Wave::new(store.get(7));
        let values = (0..10_000).map(|n| value(if n < 1000 { 0.06 } else { 0.7 })).collect();
        store.set_whole(7, Envelope::whole(values).unwrap());
        (store, wave)
    }

    fn shares(wave: &Wave, envelope: &Envelope) -> [f32; 3] {
        [5.0, 50.0, 90.0].map(|at| wave.share(envelope, at, at + 0.1).unwrap_or(0.0))
    }

    #[test]
    fn a_waveform_that_arrives_grows_and_comes_to_rest() {
        let (mut store, mut wave) = arriving();
        let envelope = store.get(7).unwrap();
        let mut last = [0.05 / 0.166, 0.0, 0.0];
        for frame in 0.. {
            assert!(frame < 180, "it never comes to rest");
            let moves = wave.step(Some(envelope), FRAME, FRAME);
            let now = shares(&wave, envelope);
            assert!(now.iter().zip(last).all(|(now, last)| (now - last).abs() < 0.08), "frame {frame}: {last:?} to {now:?}");
            last = now;
            if !moves {
                break;
            }
        }
        assert!(wave.is_settled());
        assert!(last.iter().zip([0.06 / 0.7, 1.0, 1.0]).all(|(is, wanted)| (is - wanted).abs() < 0.01), "{last:?}");
        assert!(!wave.step(Some(envelope), FRAME, FRAME) && shares(&wave, envelope) == last);
        // one that was never drawn otherwise has nowhere to come from
        assert_eq!(shares(&Wave::new(Some(envelope)), envelope), last);

        // nothing was known at all
        let mut wave = Wave::new(None);
        assert!(!wave.step(None, FRAME, FRAME));
        store.forget_before(7);
        let envelope = store.get(7).unwrap();
        assert!(wave.step(Some(envelope), FRAME, FRAME) && shares(&wave, envelope).iter().all(|share| *share < 0.08));
    }

    #[test]
    fn a_waveform_grows_at_the_same_speed_at_any_frame_rate() {
        let (mut store, wave) = arriving();
        let envelope = store.get(7).unwrap();
        let after_half_a_second = |rate: u8| {
            let mut wave = wave;
            for _ in 0..rate / 2 {
                assert!(wave.step(Some(envelope), 1.0 / f32::from(rate), 1.0 / f32::from(rate)));
            }
            shares(&wave, envelope)
        };
        let (slow, fast) = (after_half_a_second(30), after_half_a_second(60));
        assert!(slow.iter().zip(fast).all(|(slow, fast)| (slow - fast).abs() < 1e-3), "{slow:?} {fast:?}");
        assert!((0.8..0.95).contains(&slow[1]), "{slow:?}");
    }

    #[test]
    fn a_new_reference_moves_the_bars_slowly() {
        let mut envelope = Envelope::default();
        envelope.put(0.0, &[value(0.1); 1000]);
        let mut wave = Wave::new(Some(&envelope));
        let before = wave.share(&envelope, 5.0, 5.1).unwrap();
        envelope.put(10.0, &[value(0.8); 1000]);
        assert!(wave.step(Some(&envelope), FRAME, FRAME));
        let next = wave.share(&envelope, 5.0, 5.1).unwrap();
        assert!(next < before && before - next < 0.05, "{before} to {next}");
        assert!((0..120).any(|_| !wave.step(Some(&envelope), FRAME, FRAME)), "it ends soon");
        assert!(close(wave.share(&envelope, 5.0, 5.1).unwrap(), 0.125));
        // a share of the height is never more than all of it
        assert!(wave.share(&envelope, 15.0, 15.1).unwrap() <= 1.0);
    }

    #[test]
    fn a_small_change_asks_for_no_frame_and_makes_no_step() {
        let mut envelope = Envelope::default();
        envelope.put(0.0, &[value(0.3); 1000]);
        let mut wave = Wave::new(Some(&envelope));
        let mut last = wave.share(&envelope, 5.0, 5.1).unwrap();
        envelope.put(10.0, &[value(0.34); 1000]);
        for _ in 0..40 {
            assert!(!wave.step(Some(&envelope), FRAME, 0.16));
            let now = wave.share(&envelope, 5.0, 5.1).unwrap();
            assert!((last - now).abs() < 0.025, "{last} to {now}");
            last = now;
        }
        assert!((last - 0.3 / 0.34).abs() < 0.01, "{last}");
    }

    #[test]
    fn bars_of_nothing_are_none() {
        let axis = axis(&[86_400.0; 2], 1);
        let now = Now { has_lyrics: true, ..now(43_000.0) };
        let (view, zooms) = settled(Wish::Level(Level::Lyrics), &now, &axis);
        let of = |from, to| bars(&axis.spans[1], None, &view, &now, zooms, from, to, true).collect::<Vec<_>>();
        for (from, to) in [(100.0, 100.0), (200.0, 100.0), (f32::NAN, 100.0), (0.0, f32::NAN), (0.0, 3.0)] {
            assert!(of(from, to).is_empty(), "{from} to {to}");
        }
        // a day at 235 points a second: the bars are still where they belong
        let bars = of(0.0, WIDTH);
        assert!(bars.len() > 250 && bars.len() <= 1440 / 5 + 2);
        assert!(bars.windows(2).all(|pair| (pair[1].x - pair[0].x - 5.0).abs() < 0.01));
        assert!(bars.iter().all(|b| (0.0..=WIDTH).contains(&b.x)));
    }
}
