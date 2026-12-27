//! Where the flood of the main view ends, and which area it covers.

use std::f32::consts::{FRAC_PI_2, TAU};

use eframe::egui::{lerp, pos2, Pos2, Rect};

use crate::pulse::Pulse;
use crate::theme::color::Duo;

/// The front's x at this many heights, evenly from top to bottom.
pub const EDGE_POINTS: usize = 129;
pub type Edge = [f32; EDGE_POINTS];

/// The seconds in which the flood of the last song runs out.
const RUN_OUT: f32 = 1.1;
/// The seconds in which the waves rise and fall.
const SWELL: f32 = 1.0;
/// The time constant with which the front follows a jump.
const FOLLOW: f32 = 0.1;
/// What begins after a longer time than this without a frame starts with `FIRST_STEP`, or it would
/// jump: while the front moves, only the change to another song, and out of rest everything.
const PAUSE: f32 = 0.2;
const REST: f32 = 0.1;
const FIRST_STEP: f32 = 1.0 / 60.0;
/// After this many seconds both waves are where they began.
const PERIOD: f32 = TAU / 0.3;
/// No coordinate lies further away, so that differences and products stay finite.
const FAR: f32 = 1e6;

/// A cover, of which only the part inside `clip` can be seen.
#[derive(Clone)]
pub struct Hole {
    pub rect: Rect,
    pub radius: f32,
    pub clip: Rect,
}

/// Where a wall ends that flows in over `area`.
#[derive(Clone)]
pub struct Shore {
    pub area: Rect,
    pub edge: Edge,
    /// The wall comes from the right: left and right change places.
    pub mirrored: bool,
    /// What lies over both the wall and the page.
    pub tiles: Vec<Rect>,
}

/// Which part of the view a flood covers. While a wall flows in, one flood covers the wall and one the page,
/// each without its own covers. All that lies outside the wall's area belongs to `RightOf`.
#[derive(Clone)]
pub enum Side {
    Everywhere,
    LeftOf(Shore),
    RightOf(Shore),
}

pub struct Now {
    pub song: Option<u64>,
    /// The part of the song that has been played. Without a length it is not a number.
    pub share: f32,
    pub is_dragged: bool,
    pub playing: bool,
    pub ground: Duo,
    /// How strongly the front moves with the music, from 0 to 1.
    pub amount: f32,
}

pub struct Tide {
    pub front: f32,
    pub edge: Edge,
    pub flood: Duo,
    pub moves: bool,
}

#[derive(Default)]
pub struct Flood {
    song: Option<u64>,
    /// The colours of the flood in the last frame.
    duo: Option<Duo>,
    /// The front as a share of the width, so that a new window size moves it along.
    at: f32,
    /// How far the waves have risen, from 0 to 1.
    live: f32,
    /// How strongly the front moves with the music, on its way to [`Now::amount`]: this is before [`smooth`].
    strength: f32,
    time: f32,
    run_out: Option<RunOut>,
    moves: bool,
}

struct RunOut {
    from: f32,
    passed: f32,
}

impl Flood {
    /// `dt` is the real time since the last step, however long it was. Song, playing position and
    /// `ground` change in the same step.
    pub fn step(&mut self, now: Now, dt: f32, screen: Rect, pulse: &Pulse) -> Tide {
        let begins = if self.moves { dt > PAUSE && now.song != self.song && self.run_out.is_none() } else { dt > REST };
        let dt = if begins { FIRST_STEP } else { near(dt).max(0.0) };
        let place = (now.song.is_some() && now.share.is_finite() && now.share >= 0.0).then(|| now.share.min(1.0));
        let (left, width) = (near(screen.left()), near(screen.width()).max(0.0));

        if now.song != self.song {
            self.song = now.song;
            if self.run_out.is_none() && (self.at > 0.0 || self.live > 0.0) {
                self.run_out = Some(RunOut { from: self.at, passed: 0.0 });
            }
        }
        let is_dragged = now.is_dragged && place.is_some();
        if is_dragged && self.run_out.take().is_some() {
            self.live = 0.0;
        }

        // what is left of the old flood, and the time that belongs to the new one
        let (mut rest, mut since) = (1.0, dt);
        if let Some(run_out) = &mut self.run_out {
            run_out.passed += dt;
            if run_out.passed < RUN_OUT {
                rest = 1.0 - smooth(run_out.passed / RUN_OUT);
                self.at = run_out.from * rest;
            } else {
                since = run_out.passed - RUN_OUT;
                (self.at, self.live) = (0.0, 0.0);
                self.run_out = None;
            }
        }
        let plays = now.playing && place.is_some();
        let (step, amount) = (since / SWELL, within_one(now.amount));
        let wanted = before_smooth(amount);
        // Without waves nobody sees it change.
        self.strength = if self.live > 0.0 { towards(self.strength, wanted, step) } else { wanted };
        let amount = if self.strength == wanted { amount } else { smooth(self.strength) };
        self.live = towards(self.live, if plays { 1.0 } else { 0.0 }, step);
        let goal = place.unwrap_or(0.0);
        if self.run_out.is_none() {
            self.duo = Some(now.ground);
            self.at += (goal - self.at) * (1.0 - (-since / FOLLOW).exp());
            if is_dragged || (goal - self.at).abs() * width < 0.1 {
                self.at = goal;
            }
        }
        let live = smooth(self.live) * rest * amount;
        self.time = (self.time + dt) % PERIOD;
        self.moves = self.run_out.is_some() || self.at != goal || live > 0.0 || plays;

        let front = left + self.at * width;
        let height = screen.height();
        Tide {
            front,
            edge: std::array::from_fn(|i| front + displacement(i as f32 / (EDGE_POINTS - 1) as f32 * height, height, self.time, live, pulse)),
            flood: self.duo.unwrap_or(now.ground),
            moves: self.moves,
        }
    }
}

/// How far the front is off its place at height `y`. `live` from 0 to 1 is the share of its movement.
pub fn displacement(y: f32, height: f32, time: f32, live: f32, pulse: &Pulse) -> f32 {
    let live = within_one(live);
    if live == 0.0 {
        return 0.0;
    }
    let (y, time) = (near(y), near(time));
    let share = within_one(y / height);
    let band = (6.0 * share).floor().min(5.0);
    let loudness = |band: f32| pulse.band(band as usize, 0.1 * share);
    let band = lerp(loudness(band)..=loudness(band + 1.0), smooth(6.0 * share - band));
    let reach = live * (12.0 + 60.0 * pulse.kick(0.35 * share) + 44.0 * band);
    0.5 * reach * (0.021 * y + 2.1 * time).sin() + 0.32 * reach * (0.052 * y - 3.3 * time).sin()
}

/// Where the wall over `area` ends when `t` of its time has passed, with the waves of the front.
fn wall_edge(area: Rect, t: f32, mirrored: bool, tide: &Tide) -> Edge {
    let (from, to) = if mirrored { (area.right(), area.left()) } else { (area.left(), area.right()) };
    let place = lerp(from..=to, smooth(t));
    let waves = smooth(4.0 * t.min(1.0 - t));
    tide.edge.map(|x| place + (x - tide.front) * waves)
}

impl Shore {
    /// The wall over `area` when `t` of its time has passed.
    pub fn new(area: Rect, t: f32, mirrored: bool, tide: &Tide) -> Self {
        Self { area, edge: wall_edge(area, t, mirrored, tide), mirrored, tiles: Vec::new() }
    }

    /// Whether `place` lies on the wall's side of the edge.
    pub fn is_on_wall(&self, place: Pos2, screen: Rect) -> bool {
        (place.x < edge_at(&self.edge, screen, place.y)) != self.mirrored
    }
}

/// The place of an edge at the height `y` of the `screen`.
pub fn edge_at(edge: &Edge, screen: Rect, y: f32) -> f32 {
    let row = within_one((y - screen.top()) / screen.height()) * (EDGE_POINTS - 1) as f32;
    let above = (row as usize).min(EDGE_POINTS - 2);
    lerp(edge[above]..=edge[above + 1], row - above as f32)
}

/// One side of a hole or of the flood, between two heights.
struct Line {
    top: Pos2,
    bottom: Pos2,
    /// 1 where something begins on its right that is not flooded, -1 where it ends.
    step: i32,
    /// The flooded piece on its right: the line at the other side and the height where it began.
    piece: Option<(usize, f32)>,
}

impl Line {
    fn x(&self, y: f32) -> f32 {
        lerp(self.top.x..=self.bottom.x, (y - self.top.y) / (self.bottom.y - self.top.y))
    }
}

/// The part of `screen` left of `edge` without the `holes`, as triangles that do not overlap.
///
/// A line runs from top to bottom over all sides of all shapes. Between two sides that are next to
/// each other the area is flooded or not, and it stays so until a side ends, begins or crosses another.
pub fn mesh(edge: &Edge, screen: Rect, holes: &[Hole]) -> Vec<Pos2> {
    let screen = Rect::from_min_max(near_pos(screen.min), near_pos(screen.max));
    let flooded = Rect { max: pos2(edge.iter().copied().fold(screen.left(), f32::max).min(screen.right()), screen.bottom()), ..screen };
    if !flooded.is_positive() {
        return Vec::new();
    }
    let mut lines = Vec::with_capacity(2 * EDGE_POINTS + 40 * holes.len());
    add_line(&mut lines, flooded.left_top(), flooded.left_bottom(), flooded, -1);
    let row = |i: usize| lerp(flooded.y_range(), i as f32 / (EDGE_POINTS - 1) as f32);
    for i in 1..EDGE_POINTS {
        add_line(&mut lines, pos2(edge[i - 1], row(i - 1)), pos2(edge[i], row(i)), flooded, 1);
    }
    for hole in holes {
        add_hole(&mut lines, hole, flooded);
    }
    lines.sort_unstable_by(|a, b| a.top.y.total_cmp(&b.top.y));

    let mut out = Vec::with_capacity(6 * lines.len());
    let mut active: Vec<(usize, f32, f32)> = Vec::new();
    let mut coming = 0;
    let mut y = flooded.top();
    while y < flooded.bottom() {
        active.retain(|&(line, ..)| {
            let stays = lines[line].bottom.y > y;
            if !stays {
                close(&mut lines, line, y, &mut out);
            }
            stays
        });
        while lines.get(coming).is_some_and(|line| line.top.y <= y) {
            active.push((coming, 0.0, 0.0));
            coming += 1;
        }
        let begins = lines.get(coming).map_or(flooded.bottom(), |line| line.top.y);
        let mut next = active.iter().map(|&(line, ..)| lines[line].bottom.y).fold(begins, f32::min);
        for (line, above, below) in &mut active {
            (*above, *below) = (lines[*line].x(y), lines[*line].x(next));
        }
        active.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.2.total_cmp(&b.2)));
        let end = next;
        for pair in active.windows(2) {
            let (before, after) = (pair[1].1 - pair[0].1, pair[0].2 - pair[1].2);
            if after > 1e-3 {
                // at least a small step, or rounding could keep it at the same crossing
                let crossing = (y + (end - y) * before / (before + after)).max(y + 0.01);
                if crossing > y {
                    next = next.min(crossing);
                }
            }
        }
        let mut blocked = 1;
        for i in 0..active.len() {
            let line = active[i].0;
            blocked += lines[line].step;
            let right = active.get(i + 1).filter(|_| blocked == 0).map(|right| right.0);
            if lines[line].piece.map(|piece| piece.0) != right {
                close(&mut lines, line, y, &mut out);
                lines[line].piece = right.map(|right| (right, y));
            }
        }
        y = next;
    }
    for (line, ..) in active {
        close(&mut lines, line, y, &mut out);
    }
    out
}

/// Ends the flooded piece on the right of a line at height `y`.
fn close(lines: &mut [Line], line: usize, y: f32, out: &mut Vec<Pos2>) {
    let Some((right, top)) = lines[line].piece.take() else { return };
    let (left, right) = (&lines[line], &lines[right]);
    let (a, d) = (pos2(left.x(top), top), pos2(left.x(y), y));
    let (b, c) = (pos2(right.x(top).max(a.x), top), pos2(right.x(y).max(d.x), y));
    if b.x > a.x || c.x > d.x {
        out.extend([a, b, c, a, c, d]);
    }
}

fn add_hole(lines: &mut Vec<Line>, hole: &Hole, flooded: Rect) {
    let seen = flooded.intersect(hole.clip);
    if !hole.rect.is_finite() || !seen.is_positive() {
        return;
    }
    let rect = Rect::from_min_max(near_pos(hole.rect.min), near_pos(hole.rect.max));
    if !rect.intersect(seen).is_positive() {
        return;
    }
    let radius = near(hole.radius).min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.0);
    let mut side = |top: (f32, f32), bottom: (f32, f32)| {
        add_line(lines, pos2(rect.left() + top.1, top.0), pos2(rect.left() + bottom.1, bottom.0), seen, 1);
        add_line(lines, pos2(rect.right() - top.1, top.0), pos2(rect.right() - bottom.1, bottom.0), seen, -1);
    };
    // the corners that egui gives a cover of this radius
    let parts = match radius {
        ..=0.0 => 0,
        ..=2.0 => 2,
        ..=5.0 => 4,
        ..18.0 => 8,
        ..50.0 => 16,
        _ => 32,
    };
    let corner = |part: i32| {
        let (sin, cos) = (part as f32 / parts as f32 * FRAC_PI_2).sin_cos();
        (radius * (1.0 - cos), radius * (1.0 - sin))
    };
    for part in 0..parts {
        let ((outer, far), (inner, close)) = (corner(part), corner(part + 1));
        side((rect.top() + outer, far), (rect.top() + inner, close));
        side((rect.bottom() - inner, close), (rect.bottom() - outer, far));
    }
    side((rect.top() + radius, 0.0), (rect.bottom() - radius, 0.0));
}

/// Adds the line, moved to the nearest side of `within` where it lies outside.
fn add_line(lines: &mut Vec<Line>, from: Pos2, to: Pos2, within: Rect, step: i32) {
    let (top, bottom) = (from.y.max(within.top()), to.y.min(within.bottom()));
    if top >= bottom {
        return;
    }
    let point = |y: f32| pos2(lerp(from.x..=to.x, (y - from.y) / (to.y - from.y)).max(within.left()).min(within.right()), y);
    let crossing = |x: f32| if (from.x - x) * (to.x - x) < 0.0 { lerp(from.y..=to.y, (x - from.x) / (to.x - from.x)).max(top).min(bottom) } else { top };
    let (one, other) = (crossing(within.left()), crossing(within.right()));
    let heights = [top, one.min(other), one.max(other), bottom];
    for pair in heights.windows(2).filter(|pair| pair[0] < pair[1]) {
        lines.push(Line { top: point(pair[0]), bottom: point(pair[1]), step, piece: None });
    }
}

fn near(value: f32) -> f32 {
    if value.is_finite() { value.clamp(-FAR, FAR) } else { 0.0 }
}

fn near_pos(pos: Pos2) -> Pos2 {
    pos2(near(pos.x), near(pos.y))
}

fn within_one(value: f32) -> f32 {
    if value > 0.0 { value.min(1.0) } else { 0.0 }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// What [`smooth`] makes `value` of.
fn before_smooth(value: f32) -> f32 {
    0.5 - ((1.0 - 2.0 * value).asin() / 3.0).sin()
}

fn towards(from: f32, to: f32, step: f32) -> f32 {
    if (to - from).abs() <= step { to } else { from + step.copysign(to - from) }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{pos2, vec2, Color32};

    use super::*;
    use crate::pulse::BANDS;

    const SCREEN: Rect = Rect { min: Pos2::ZERO, max: pos2(1440.0, 900.0) };
    const FRAME: f32 = 1.0 / 30.0;
    const OLD: Duo = Duo { dark: Color32::from_rgb(27, 16, 48), mid: Color32::from_rgb(91, 63, 158), light: Color32::from_rgb(217, 200, 255) };
    const NEW: Duo = Duo { dark: Color32::from_rgb(8, 32, 24), mid: Color32::from_rgb(40, 120, 90), light: Color32::from_rgb(180, 240, 210) };

    fn song(id: u64, share: f32) -> Now {
        Now { song: Some(id), share, is_dragged: false, playing: true, ground: if id == 1 { OLD } else { NEW }, amount: 1.0 }
    }

    fn paused(id: u64, share: f32) -> Now {
        Now { playing: false, ..song(id, share) }
    }

    fn quiet() -> Pulse {
        Pulse::default()
    }

    /// Everything as loud as it gets, for as long as can be looked back.
    fn loud() -> Pulse {
        let mut pulse = Pulse::default();
        for i in 0..200 {
            pulse.put(f64::from(i) * 0.01, 1.0, [1.0; BANDS]);
        }
        pulse
    }

    /// `seconds` in frames of `dt`.
    fn run(flood: &mut Flood, seconds: f32, dt: f32, pulse: &Pulse, now: impl Fn() -> Now) -> Tide {
        for _ in 1..(seconds / dt).round() as usize {
            flood.step(now(), dt, SCREEN, pulse);
        }
        flood.step(now(), dt, SCREEN, pulse)
    }

    /// A flood that has come to rest in song 1.
    fn settled(share: f32, playing: bool, pulse: &Pulse) -> Flood {
        let mut flood = Flood::default();
        run(&mut flood, 3.0, FRAME, pulse, || Now { playing, ..song(1, share) });
        flood
    }

    fn reach(tide: &Tide) -> f32 {
        tide.edge.iter().map(|x| (x - tide.front).abs()).fold(0.0, f32::max)
    }

    fn is_straight(tide: &Tide) -> bool {
        tide.edge.iter().all(|x| *x == tide.edge[0])
    }

    fn is_finite(tide: &Tide) -> bool {
        tide.front.is_finite() && tide.edge.iter().all(|x| x.is_finite())
    }

    #[test]
    fn half_the_song_is_half_the_window() {
        let tide = settled(0.5, true, &quiet()).step(song(1, 0.5), FRAME, SCREEN, &quiet());
        assert!((tide.front - 720.0).abs() <= 0.5, "{}", tide.front);
        assert!(tide.moves && tide.flood == OLD);
    }

    #[test]
    fn the_front_moves_with_the_bass_and_stays_within_its_reach() {
        for (pulse, most) in [(quiet(), 12.0 * 0.82), (loud(), 116.0 * 0.82)] {
            let mut flood = settled(0.5, true, &pulse);
            let furthest = (0..900).map(|_| reach(&flood.step(song(1, 0.5), FRAME, SCREEN, &pulse))).fold(0.0, f32::max);
            assert!((most * 0.9..=most + 1e-3).contains(&furthest), "{furthest} of {most}");
        }
        let half = || Now { amount: 0.5, ..song(1, 0.5) };
        let mut flood = settled(0.5, true, &loud());
        run(&mut flood, 1.1, FRAME, &loud(), half);
        let furthest = (0..900).map(|_| reach(&flood.step(half(), FRAME, SCREEN, &loud()))).fold(0.0, f32::max);
        assert!((58.0 * 0.82 * 0.9..=58.0 * 0.82 + 1e-3).contains(&furthest), "{furthest}");
    }

    #[test]
    fn the_bass_runs_down_and_each_height_has_its_band() {
        let reach_at = |q: f32, pulse: &Pulse| (0..600).map(|i| displacement(q * 900.0, 900.0, i as f32 * 0.05, 1.0, pulse).abs()).fold(0.0, f32::max);
        let mut beat = Pulse::default();
        for i in 0..=100 {
            beat.put(f64::from(i) * 0.01, if (70..=75).contains(&i) { 1.0 } else { 0.0 }, [0.0; BANDS]);
        }
        // the beat was 0.25 to 0.3 seconds ago
        assert!(reach_at(0.78, &beat) > 50.0 && reach_at(0.2, &beat) < 10.0, "{} {}", reach_at(0.78, &beat), reach_at(0.2, &beat));
        let mut hit = Pulse::default();
        for i in 0..=100 {
            hit.put(f64::from(i) * 0.01, 0.0, [if (94..=96).contains(&i) { 1.0 } else { 0.0 }; BANDS]);
        }
        assert!(reach_at(0.5, &hit) > 40.0 && reach_at(0.0, &hit) < 10.0 && reach_at(1.0, &hit) < 10.0);
        for band in 0..BANDS {
            let mut tone = Pulse::default();
            for i in 0..100 {
                tone.put(f64::from(i) * 0.01, 0.0, std::array::from_fn(|other| if other == band { 1.0 } else { 0.0 }));
            }
            for place in 0..7 {
                let reach = reach_at(place as f32 / 6.0, &tone);
                assert!(if place == band { reach > 35.0 } else { reach < 10.0 }, "band {band} at {place}: {reach}");
            }
            let step = (0..900).map(|y| (displacement(y as f32 + 1.0, 900.0, 1.0, 1.0, &tone) - displacement(y as f32, 900.0, 1.0, 1.0, &tone)).abs()).fold(0.0, f32::max);
            assert!(step < 3.0, "{step} from one height to the next");
        }
    }

    #[test]
    fn a_paused_front_is_straight_after_a_second_and_then_nothing_moves() {
        for frame in [1.0 / 60.0, FRAME, 1.0 / 15.0] {
            let mut flood = settled(0.5, true, &loud());
            assert!(!is_straight(&flood.step(song(1, 0.5), frame, SCREEN, &loud())));
            assert!(!is_straight(&run(&mut flood, 0.5, frame, &loud(), || paused(1, 0.5))));
            let tide = run(&mut flood, 0.7, frame, &loud(), || paused(1, 0.5));
            assert!(is_straight(&tide) && !tide.moves);
        }
    }

    #[test]
    fn the_waves_come_and_go_without_a_jump() {
        let mut flood = settled(0.5, false, &loud());
        let mut last = flood.step(paused(1, 0.5), FRAME, SCREEN, &loud());
        for frame in 0..1200 {
            let playing = frame > 300 || (frame / 20) % 2 == 0;
            let tide = flood.step(Now { playing, ..song(1, 0.5) }, FRAME, SCREEN, &loud());
            let step = tide.edge.iter().zip(last.edge).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(step < 20.0, "{step} in frame {frame}");
            last = tide;
        }
    }

    #[test]
    fn waves_that_are_allowed_again_rise_from_nothing() {
        let mut flood = Flood::default();
        let calm = || Now { amount: 0.0, ..song(1, 0.5) };
        assert!(is_straight(&run(&mut flood, 3.0, FRAME, &loud(), calm)));
        let first = flood.step(song(1, 0.5), FRAME, SCREEN, &loud());
        assert!(reach(&first) < 5.0, "{}", reach(&first));
        assert!(reach(&run(&mut flood, 1.0, FRAME, &loud(), || song(1, 0.5))) > 40.0);
    }

    #[test]
    fn another_amount_moves_the_front_no_further_than_the_music_does() {
        let furthest = |tide: &Tide, last: &Tide| tide.edge.iter().zip(last.edge).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        let of = |amount: f32| Now { amount, ..song(1, 0.5) };
        let paused_at = |amount: f32| Now { amount, ..paused(1, 0.5) };
        for frame in [1.0 / 60.0, FRAME, 1.0 / 15.0] {
            let mut flood = settled(0.5, true, &loud());
            let mut last = flood.step(of(1.0), frame, SCREEN, &loud());
            let mut most = 0.0_f32;
            for _ in 0..(40.0 / frame) as usize {
                let tide = flood.step(of(1.0), frame, SCREEN, &loud());
                most = most.max(furthest(&tide, &last));
                last = tide;
            }
            // the amounts, and how many seconds each of them holds
            for (amounts, seconds) in [(&[0.0, 1.0][..], 1.5), (&[0.3, 1.0, 0.6], 1.5), (&[0.0, 1.0, 0.4], 0.3), (&[0.0, 1.0], 0.07)] {
                for (i, amount) in amounts.iter().cycle().take(40).enumerate() {
                    for _ in 0..(seconds / frame).ceil() as usize {
                        let tide = flood.step(of(*amount), frame, SCREEN, &loud());
                        let step = furthest(&tide, &last);
                        assert!(step <= most + 0.01, "{step} after {amount}, number {i} of {amounts:?}, and {most} from the music");
                        last = tide;
                    }
                }
                run(&mut flood, 1.5, frame, &loud(), || of(1.0));
                last = flood.step(of(1.0), frame, SCREEN, &loud());
            }

            let half = run(&mut flood, 0.5, frame, &loud(), || of(0.0));
            assert!(!is_straight(&half) && half.moves);
            assert!(is_straight(&run(&mut flood, 0.6, frame, &loud(), || of(0.0))));

            run(&mut flood, 1.5, frame, &loud(), || of(1.0));
            let mut tide = flood.step(paused_at(0.0), frame, SCREEN, &loud());
            for _ in 0..(1.1 / frame) as usize {
                assert!(tide.moves || is_straight(&tide), "nobody would draw the rest");
                tide = flood.step(paused_at(0.0), frame, SCREEN, &loud());
            }
            assert!(is_straight(&tide) && !tide.moves);
        }
    }

    #[test]
    fn a_new_song_lets_the_old_flood_run_out_in_its_own_colours() {
        let mut flood = settled(0.5, true, &loud());
        let mut last = flood.step(song(1, 0.5), FRAME, SCREEN, &loud());
        for frame in 1..33 {
            let tide = flood.step(song(2, 0.0), FRAME, SCREEN, &loud());
            assert!(tide.flood == OLD && tide.moves, "frame {frame}");
            assert!(tide.front < last.front, "{} after {}", tide.front, last.front);
            last = tide;
        }
        assert!(last.edge.iter().all(|x| *x < 10.0), "{:?}", last.edge);
        let mut tide = flood.step(song(2, 0.25), FRAME, SCREEN, &loud());
        if tide.flood == OLD {
            // 33 frames of 1/30 s are 1.1 s only as far as f32 goes
            tide = flood.step(song(2, 0.25), FRAME, SCREEN, &loud());
        }
        assert!(tide.flood == NEW && tide.front < 0.3 * 360.0, "{}", tide.front);
        assert!(tide.edge.iter().all(|x| (x - tide.front).abs() < 1.0));
        assert!((run(&mut flood, 2.0, FRAME, &loud(), || song(2, 0.25)).front - 360.0).abs() < 0.5);
    }

    #[test]
    fn a_song_that_ends_takes_its_flood_along() {
        let mut flood = settled(0.9, true, &loud());
        let none = || Now { song: None, share: f32::NAN, playing: false, ..song(2, 0.0) };
        let tide = run(&mut flood, 0.5, FRAME, &loud(), none);
        assert!(tide.flood == OLD && tide.front > 100.0 && tide.moves);
        let tide = run(&mut flood, 1.0, FRAME, &loud(), none);
        assert!(tide.edge.iter().all(|x| *x == 0.0) && !tide.moves);
        // nothing is left that could run out
        let tide = flood.step(song(2, 0.5), FRAME, SCREEN, &loud());
        assert!(tide.flood == NEW && tide.front > 0.0);
    }

    #[test]
    fn skipping_through_songs_never_makes_the_front_jump() {
        let pulse = loud();
        let mut flood = settled(0.95, true, &pulse);
        let mut last = flood.step(song(1, 0.95), FRAME, SCREEN, &pulse);
        let mut change = None;
        for frame in 0..150 {
            let id = 2 + (frame / 6).min(15);
            let tide = flood.step(song(id, 0.6), FRAME, SCREEN, &pulse);
            let step = tide.edge.iter().zip(last.edge).map(|(a, b)| (a - b).abs()).fold((tide.front - last.front).abs(), f32::max);
            assert!(step <= 0.3 * SCREEN.width(), "{step} in frame {frame}");
            if tide.flood != last.flood {
                assert!(last.edge.iter().all(|x| *x < 10.0), "the colours change in frame {frame} with the front at {}", last.front);
                assert!(change.replace(frame).is_none() && tide.flood == NEW);
            }
            last = tide;
        }
        // the first skip lets the old flood run out, and the others do not hold it up
        assert!(matches!(change, Some(32..=34)), "{change:?}");
        assert!((last.front - 0.6 * 1440.0).abs() < 0.5);
    }

    #[test]
    fn the_same_time_gives_the_same_front_at_any_frame_rate() {
        // after a jump, in the middle of the change to the next song, and after it
        for seconds in [0.2_f32, 2.6, 4.0, 6.0] {
            let at = |rate: usize| {
                let mut flood = Flood::default();
                let frames = (seconds * rate as f32).round() as usize;
                let steps = (1..=frames).map(|frame| {
                    let time = frame as f32 / rate as f32;
                    let now = if time <= 2.0 { song(1, 0.4 + time / 200.0) } else { song(2, (time - 2.0) / 200.0) };
                    flood.step(now, 1.0 / rate as f32, SCREEN, &loud())
                });
                steps.last().unwrap()
            };
            let ends = [15, 30, 60].map(at);
            for other in &ends[1..] {
                let apart = other.edge.iter().zip(ends[0].edge).map(|(a, b)| (a - b).abs()).fold((other.front - ends[0].front).abs(), f32::max);
                assert!(apart <= 1.0, "{apart} after {seconds} s");
            }
        }
    }

    #[test]
    fn a_long_gap_between_frames_starts_no_jump() {
        for next in [|| song(1, 0.9), || song(2, 0.0), || paused(1, 0.1)] {
            let first = |dt| settled(0.5, false, &loud()).step(next(), dt, SCREEN, &loud());
            let (long, short) = (first(0.5), first(1.0 / 60.0));
            assert!(long.front == short.front && long.edge == short.edge && long.front != 720.0);
        }
    }

    #[test]
    fn a_window_without_focus_keeps_its_speed() {
        let mut flood = settled(0.5, true, &quiet());
        assert!(run(&mut flood, 1.2, 0.15, &quiet(), || song(2, 0.0)).flood == NEW);
    }

    #[test]
    fn a_hidden_window_keeps_the_pace() {
        for frame in [0.21, 0.5] {
            let after = |playing, next: fn() -> Now| {
                let mut flood = settled(0.5, playing, &loud());
                let tide = run(&mut flood, 3.0, frame, &loud(), next);
                (tide, flood.live)
            };
            let (tide, live) = after(true, || song(2, 0.1));
            assert!(tide.flood == NEW && (tide.front - 144.0).abs() < 0.5 && live == 1.0, "new song, {frame}: {} {live}", tide.front);
            let (tide, _) = after(true, || paused(1, 0.5));
            assert!(is_straight(&tide) && !tide.moves, "pause, {frame}: {}", reach(&tide));
            let (tide, live) = after(false, || song(1, 0.5));
            assert!(tide.moves && live == 1.0, "resumed, {frame}: {live}");
            for playing in [true, false] {
                let (tide, _) = after(playing, if playing { || song(1, 0.9) } else { || paused(1, 0.9) });
                assert!((tide.front - 1296.0).abs() < 0.5, "seek, {frame}: {}", tide.front);
            }
        }
    }

    #[test]
    fn a_new_song_in_a_hidden_window_starts_with_a_short_step() {
        let first = |dt| settled(0.5, true, &loud()).step(song(2, 0.0), dt, SCREEN, &loud());
        let (long, short) = (first(0.5), first(1.0 / 60.0));
        assert!(long.flood == OLD && long.front == short.front && long.edge == short.edge);
    }

    #[test]
    fn songs_skipped_in_a_hidden_window_do_not_hold_up_the_run_out() {
        let mut flood = settled(0.5, true, &quiet());
        let floods: Vec<Duo> = (2..6).map(|id| flood.step(song(id, 0.0), 0.5, SCREEN, &quiet()).flood).collect();
        // 1/60, 0.52, 1.02 and 1.52 seconds
        assert!(floods == [OLD, OLD, OLD, NEW], "{floods:?}");
    }

    #[test]
    fn a_frame_of_several_seconds_ends_the_run_out() {
        let mut flood = settled(0.5, true, &quiet());
        assert!(run(&mut flood, 0.5, FRAME, &quiet(), || song(2, 0.1)).flood == OLD);
        let tide = flood.step(song(2, 0.1), 4.0, SCREEN, &quiet());
        assert!(tide.flood == NEW && (tide.front - 144.0).abs() < 0.5, "{}", tide.front);
    }

    #[test]
    fn a_change_of_song_makes_no_jump_at_a_low_frame_rate() {
        for frame in [FRAME, 1.0 / 15.0, 0.15] {
            let mut flood = settled(0.95, true, &loud());
            let mut last = flood.step(song(1, 0.95), frame, SCREEN, &loud());
            for i in 0..(3.0 / frame) as usize {
                let tide = flood.step(song(2, 0.0), frame, SCREEN, &loud());
                let step = tide.edge.iter().zip(last.edge).map(|(a, b)| (a - b).abs()).fold((tide.front - last.front).abs(), f32::max);
                assert!(step <= 0.3 * SCREEN.width(), "{step} in frame {i} of {frame}");
                last = tide;
            }
        }
    }

    #[test]
    fn going_back_to_the_first_song_does_not_turn_the_run_out_round() {
        let mut flood = settled(0.6, true, &loud());
        let mut last = run(&mut flood, 0.5, FRAME, &loud(), || song(2, 0.0));
        for frame in 0..17 {
            let tide = flood.step(song(1, 0.4), FRAME, SCREEN, &loud());
            assert!(tide.front < last.front, "{} after {} in frame {frame}", tide.front, last.front);
            last = tide;
        }
        assert!(last.edge.iter().all(|x| *x < 10.0), "{}", last.front);
        let tide = run(&mut flood, 2.0, FRAME, &loud(), || song(1, 0.4));
        assert!(tide.flood == OLD && (tide.front - 576.0).abs() < 0.5, "{}", tide.front);
    }

    #[test]
    fn a_pause_does_not_stop_the_run_out() {
        let mut flood = settled(0.6, true, &loud());
        let mut last = run(&mut flood, 0.5, FRAME, &loud(), || song(2, 0.0));
        for frame in 0..17 {
            let tide = flood.step(paused(2, 0.25), FRAME, SCREEN, &loud());
            assert!(tide.flood == OLD && tide.moves && tide.front < last.front, "{} after {} in frame {frame}", tide.front, last.front);
            last = tide;
        }
        for _ in 0..60 {
            last = flood.step(paused(2, 0.25), FRAME, SCREEN, &loud());
            assert!(last.flood == OLD || is_straight(&last));
        }
        assert!(last.flood == NEW && (last.front - 360.0).abs() < 0.5 && !last.moves, "{}", last.front);
    }

    #[test]
    fn a_song_without_a_length_has_no_flood() {
        for share in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.1] {
            let mut flood = Flood::default();
            let tide = run(&mut flood, 2.0, FRAME, &loud(), || song(1, share));
            assert!(tide.front == 0.0 && tide.edge.iter().all(|x| *x == 0.0) && !tide.moves, "{share}");
            // it was known before
            let mut flood = settled(0.5, true, &loud());
            assert!(is_finite(&flood.step(song(1, share), FRAME, SCREEN, &loud())));
            let tide = run(&mut flood, 2.0, FRAME, &loud(), || song(1, share));
            assert!(tide.front == 0.0 && is_straight(&tide), "{share}");
        }
        assert!(settled(7.0, true, &quiet()).step(song(1, 7.0), FRAME, SCREEN, &quiet()).front == 1440.0);
    }

    #[test]
    fn a_dragged_front_follows_at_once() {
        let mut flood = settled(0.1, true, &loud());
        let drag = |id, share| Now { is_dragged: true, ..song(id, share) };
        for share in [0.8, 0.3, 0.31, 0.0, 1.0] {
            assert_eq!(flood.step(drag(1, share), FRAME, SCREEN, &loud()).front, share * 1440.0);
        }
        // while the last song runs out
        run(&mut flood, 0.3, FRAME, &loud(), || song(2, 0.0));
        let tide = flood.step(drag(2, 0.7), FRAME, SCREEN, &loud());
        assert!((tide.front - 0.7 * 1440.0).abs() < 1e-3 && tide.flood == NEW);
    }

    #[test]
    fn a_new_window_size_moves_the_front_with_it() {
        let mut flood = settled(0.5, false, &quiet());
        let narrow = Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 640.0));
        let tide = flood.step(paused(1, 0.5), FRAME, narrow, &quiet());
        assert!((tide.front - 500.0).abs() < 0.1 && !tide.moves, "{}", tide.front);
    }

    #[test]
    fn strange_values_stay_finite() {
        const STRANGE: [f32; 10] = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, f32::MIN, 0.0, -0.0, -1.0, 1e-38, 0.5];
        let mut flood = Flood::default();
        let mut seed = 1_u32;
        let mut pick = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            STRANGE[(seed >> 16) as usize % STRANGE.len()]
        };
        for i in 0..20_000 {
            let screen = Rect::from_min_max(pos2(pick(), pick()), pos2(pick(), pick()));
            let now = Now { song: (i % 7 != 0).then_some(i / 50), is_dragged: i % 5 == 0, playing: i % 3 != 0, amount: pick(), ..song(1, pick()) };
            let tide = flood.step(now, pick(), screen, &loud());
            assert!(is_finite(&tide));
            assert!(displacement(pick(), pick(), pick(), pick(), &loud()).abs() <= 116.0 * 0.82 + 1e-3);
            let edge = std::array::from_fn(|_| pick());
            let holes: Vec<Hole> = (0..4)
                .map(|_| Hole {
                    rect: Rect::from_min_max(pos2(pick(), pick()), pos2(pick(), pick())),
                    radius: pick(),
                    clip: Rect::from_min_max(pos2(pick(), pick()), pos2(pick(), pick())),
                })
                .collect();
            for (edge, screen) in [(&edge, screen), (&edge, SCREEN), (&tide.edge, SCREEN)] {
                assert!(mesh(edge, screen, &holes).iter().all(|point| point.is_finite()));
            }
        }
        // and it still works
        assert!((run(&mut flood, 3.0, FRAME, &quiet(), || song(9, 0.5)).front - 720.0).abs() < 0.5);
        flood.step(song(9, 0.5), f32::INFINITY, SCREEN, &loud());
        let [one, two] = [0, 1].map(|_| flood.step(song(9, 0.5), FRAME, SCREEN, &loud()));
        assert!(one.edge != two.edge, "the waves stand still");
    }

    #[test]
    fn the_edge_of_a_wall_goes_from_one_side_to_the_other_with_the_waves_of_the_front() {
        let area = Rect::from_min_max(pos2(190.0, 0.0), pos2(1440.0, 600.0));
        let tide = settled(0.3, true, &loud()).step(song(1, 0.3), FRAME, SCREEN, &loud());
        assert!(reach(&tide) > 20.0);
        for (mirrored, from, to) in [(false, 190.0, 1440.0), (true, 1440.0, 190.0)] {
            assert!(wall_edge(area, 0.0, mirrored, &tide).iter().all(|x| *x == from));
            assert!(wall_edge(area, 1.0, mirrored, &tide).iter().all(|x| *x == to));
            let middle = wall_edge(area, 0.5, mirrored, &tide);
            for (x, front) in middle.iter().zip(tide.edge) {
                assert!((x - 815.0 - (front - tide.front)).abs() < 1e-2, "{x} at {front}");
            }
            let mut last = wall_edge(area, 0.0, mirrored, &tide);
            for step in 1..=60 {
                let edge = wall_edge(area, step as f32 / 60.0, mirrored, &tide);
                let most = edge.iter().zip(last).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
                assert!(most < 50.0, "{most} in step {step}");
                last = edge;
            }
        }
    }

    #[test]
    fn an_edge_has_a_place_at_every_height() {
        let edge = slanted(100.0, 1000.0);
        for (y, wanted) in [(-5.0, 100.0), (0.0, 100.0), (450.0, 550.0), (451.0, 551.0), (900.0, 1000.0), (2000.0, 1000.0)] {
            let x = edge_at(&edge, SCREEN, y);
            assert!((x - wanted).abs() < 0.1, "{x} at {y}");
        }
    }

    fn hole(rect: Rect, radius: f32) -> Hole {
        Hole { rect, radius, clip: Rect::EVERYTHING }
    }

    fn square(x: f32, y: f32, side: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(side, side))
    }

    fn area(triangles: &[Pos2]) -> f32 {
        let double = |t: &[Pos2; 3]| {
            let [[ax, ay], [bx, by], [cx, cy]] = t.map(|point| [f64::from(point.x), f64::from(point.y)]);
            (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)
        };
        let (triangles, rest) = triangles.as_chunks::<3>();
        let turned = triangles.iter().find(|t| double(t) < -1e-3);
        assert!(rest.is_empty() && turned.is_none(), "all turn the same way: {turned:?}");
        triangles.iter().map(|t| double(t) / 2.0).sum::<f64>() as f32
    }

    fn slanted(from: f32, to: f32) -> Edge {
        std::array::from_fn(|i| from + (to - from) * i as f32 / (EDGE_POINTS - 1) as f32)
    }

    #[test]
    fn a_hole_is_what_can_be_seen_of_a_cover() {
        let whole = 700.0 * 900.0;
        let corners = |radius: f32| (4.0 - std::f32::consts::PI) * radius * radius;
        let disc = |radius: f32| std::f32::consts::PI * radius * radius;
        let lens = 2.0 * 100.0_f32.powi(2) * 0.5_f32.acos() - 50.0 * (4.0 * 100.0_f32.powi(2) - 100.0_f32.powi(2)).sqrt();
        let check = |name: &str, edge: &Edge, holes: &[Hole], expected: f32| {
            let is = area(&mesh(edge, SCREEN, holes));
            assert!((is - expected).abs() <= expected * 0.005, "{name}: {is} instead of {expected}");
        };
        let straight = [700.0; EDGE_POINTS];
        check("none", &straight, &[], whole);
        check("rectangle", &straight, &[hole(square(100.0, 200.0, 300.0), 0.0)], whole - 90_000.0);
        check("round corners", &straight, &[hole(square(100.0, 200.0, 300.0), 14.0)], whole - 90_000.0 + corners(14.0));
        check("disc", &straight, &[hole(square(100.0, 200.0, 400.0), 200.0)], whole - disc(200.0));
        check("radius too large", &straight, &[hole(square(100.0, 200.0, 400.0), 900.0)], whole - disc(200.0));
        let two = [hole(square(100.0, 200.0, 300.0), 0.0), hole(square(300.0, 400.0, 300.0), 0.0)];
        check("overlap", &straight, &two, whole - 170_000.0);
        let two = [hole(square(100.0, 200.0, 200.0), 100.0), hole(square(200.0, 200.0, 200.0), 100.0)];
        check("overlapping discs", &straight, &two, whole - 2.0 * disc(100.0) + lens);
        let twice = [hole(square(100.0, 200.0, 400.0), 200.0), hole(square(100.0, 200.0, 400.0), 200.0)];
        check("the same twice", &straight, &twice, whole - disc(200.0));
        check("across the front", &straight, &[hole(square(500.0, 200.0, 400.0), 200.0)], whole - disc(200.0) / 2.0);
        // from the corner of the square at the top to the one at the bottom
        let slope = slanted(1000.0, 100.0);
        check("across a slanted front", &slope, &[hole(square(0.0, 0.0, 900.0), 0.0)], 550.0 * 900.0 - (900.0 * 900.0 - 800.0 * 800.0 / 2.0));
        // each step of the front crosses the side of the hole
        let jagged = std::array::from_fn(|i| if i % 2 == 0 { 600.0 } else { 800.0 });
        check("across a jagged front", &jagged, &[hole(Rect::from_min_max(pos2(700.0, 0.0), pos2(1000.0, 900.0)), 0.0)], 675.0 * 900.0);
        check("outside", &straight, &[hole(square(2000.0, 0.0, 100.0), 9.0), hole(square(0.0, -200.0, 100.0), 9.0)], whole);
        check("empty", &straight, &[hole(square(50.0, 50.0, 0.0), 9.0), hole(Rect::NOTHING, 9.0), hole(Rect::NAN, 9.0)], whole);
        check("beyond the window", &[2000.0; EDGE_POINTS], &[hole(square(1340.0, 0.0, 400.0), 0.0)], 1440.0 * 900.0 - 100.0 * 400.0);
        let clip = Rect::from_min_max(pos2(0.0, 400.0), pos2(300.0, 900.0));
        let half = [Hole { rect: square(100.0, 200.0, 400.0), radius: 200.0, clip }];
        check("scrolled out in both directions", &straight, &half, whole - disc(200.0) / 4.0);
        assert!(mesh(&[0.0; EDGE_POINTS], SCREEN, &two).is_empty() && mesh(&[-50.0; EDGE_POINTS], SCREEN, &two).is_empty());
        assert!(mesh(&straight, Rect::ZERO, &two).is_empty());
    }

    #[test]
    fn a_small_hole_is_as_exact_as_a_large_one() {
        let straight = [700.0; EDGE_POINTS];
        for (side, radius) in [(4.0, 2.0), (10.0, 5.0), (36.0, 6.0), (30.0, 15.0), (36.0, 18.0), (300.0, 150.0)] {
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 400.0));
            let is = 160_000.0 - area(&mesh(&straight, screen, &[hole(square(50.0, 50.0, side), radius)]));
            let expected = side * side - (4.0 - std::f32::consts::PI) * radius * radius;
            // nowhere further off than a fifth of a point
            assert!((is - expected).abs() <= 0.2 * std::f32::consts::TAU * radius, "{side} {radius}: {is} instead of {expected}");
        }
    }

    #[test]
    fn every_spot_is_flooded_once_or_not_at_all() {
        let mut seed = 7_u32;
        let mut random = |to: f32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32 * to
        };
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0));
        let mut wrong = 0;
        let mut spots = 0;
        for _ in 0..150 {
            let (middle, height, phase) = (random(450.0), random(95.0), random(6.0));
            let edge: Edge = std::array::from_fn(|i| middle + height * (i as f32 * 0.05 + phase).sin());
            let holes: Vec<Hole> = (0..random(9.0) as usize)
                .map(|_| Hole {
                    rect: Rect::from_min_size(pos2(random(400.0) - 50.0, random(300.0) - 50.0), vec2(random(150.0), random(150.0))),
                    radius: random(80.0),
                    clip: Rect::from_min_size(pos2(random(100.0), random(100.0)), vec2(random(400.0), random(400.0))),
                })
                .collect();
            let triangles = mesh(&edge, screen, &holes);
            for _ in 0..200 {
                let spot = pos2(random(400.0), random(300.0));
                // off by the curve between two corners of a disc
                let far = |distance: f32| distance.abs() > 0.3;
                let row = spot.y / 300.0 * 128.0;
                let front = eframe::egui::lerp(edge[row as usize]..=edge[row as usize + 1], row.fract());
                let slope = (edge[row as usize + 1] - edge[row as usize]) / 300.0 * 128.0;
                let distances = holes.iter().map(|hole| {
                    let half = hole.rect.size() / 2.0;
                    let radius = hole.radius.min(half.x).min(half.y);
                    let away = (spot - hole.rect.center()).abs() - half + vec2(radius, radius);
                    let round = away.max(vec2(0.0, 0.0)).length() + away.x.max(away.y).min(0.0) - radius;
                    round.max(hole.clip.signed_distance_to_pos(spot))
                });
                let distances: Vec<f32> = distances.collect();
                if !far((spot.x - front) / (1.0 + slope * slope).sqrt()) || !distances.iter().all(|distance| far(*distance)) {
                    continue;
                }
                let expected = usize::from(spot.x < front && distances.iter().all(|distance| *distance > 0.0));
                let side = |a: Pos2, b: Pos2| (b - a).x * (spot - a).y - (b - a).y * (spot - a).x;
                let is = triangles.as_chunks::<3>().0.iter().filter(|[a, b, c]| side(*a, *b) > 0.0 && side(*b, *c) > 0.0 && side(*c, *a) > 0.0).count();
                spots += 1;
                wrong += usize::from(is != expected);
            }
        }
        // a spot may lie on the line between two triangles
        assert!(spots > 20_000 && wrong <= 3, "{wrong} of {spots}");
    }

    /// Six rows of ten covers, as on the wall.
    fn grid(radius: f32) -> Vec<Hole> {
        (0..60).map(|i| hole(square((i % 10) as f32 * 140.0 + 10.0, (i / 10) as f32 * 148.0 + 8.0, 130.0), radius)).collect()
    }

    #[test]
    fn a_page_full_of_covers_stays_a_small_mesh() {
        let edge = slanted(1300.0, 1440.0);
        let triangles = |holes: &[Hole]| mesh(&edge, SCREEN, holes).len() / 3;
        let (few, many) = (triangles(&grid(8.0)[..30]), triangles(&grid(8.0)));
        assert!(many < 3000 && many < 2 * few + 300, "{few} and {many}");
        assert_eq!(triangles(&[]), 2 * (EDGE_POINTS - 1));
    }

    #[test]
    #[ignore = "measures, in a release build: --nocapture"]
    fn what_a_frame_costs() {
        let pulse = loud();
        let pile: Vec<Hole> = (0..60).map(|i| hole(square(300.0 + (i * 37 % 60) as f32 * 3.0, 100.0 + i as f32 * 4.3, 300.0), 150.0)).collect();
        for (name, holes) in [("no holes", vec![]), ("60 squares", grid(0.0)), ("60 covers, radius 8", grid(8.0)), ("60 discs", grid(65.0)), ("60 discs in a pile", pile)] {
            let mut flood = settled(0.9, true, &pulse);
            let mut times = Vec::new();
            let mut points = 0;
            for _ in 0..2000 {
                let start = std::time::Instant::now();
                let tide = flood.step(song(1, 0.9), FRAME, SCREEN, &pulse);
                let stepped = start.elapsed();
                points = std::hint::black_box(mesh(&tide.edge, SCREEN, &holes)).len();
                times.push((start.elapsed(), stepped));
            }
            times.sort_unstable();
            let (all, step) = times[times.len() / 2];
            println!("{name}: {all:?}, of that step {step:?}, slowest 1 % {:?}, {} triangles", times[times.len() * 99 / 100].0, points / 3);
        }
    }
}
