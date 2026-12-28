//! The cover as a field of blocks that rise with the music: how high they are, where it stands, and how
//! much of it a weak graphics card has to draw.

use std::f32::consts::FRAC_PI_4;

use eframe::egui::{lerp, Pos2, Rangef, Rect, Vec2};

use crate::lyrics::smoothstep;
use crate::pulse::{Pulse, BANDS};

pub const BLOCKS: u32 = 88;
pub const RINGS: usize = 48;
pub const RING_STEP: f32 = 0.016;
/// With depth and four samples about 86 MB.
pub const MOST_PIXELS: u32 = 2_400_000;

/// What a block has at rest, and what the bass and its band add at most. The whole cover is 2 wide.
pub const HEIGHT: [f32; 3] = [0.03, 0.40, 0.36];
/// How far the eye is from the middle of the cover.
pub const CAMERA: f32 = 3.4;

/// The shader of [`crate::relief_gl`] does the same.
pub fn block_height(light: f32, ring: f32, band: f32) -> f32 {
    let [rest, bass, own] = HEIGHT;
    rest + bass * ring * (0.3 + light) + own * band * light
}

/// The bass on its way from the middle of the cover to its corners.
pub fn rings(pulse: &Pulse, amount: f32) -> [f32; RINGS] {
    let amount = share(amount);
    std::array::from_fn(|ring| pulse.kick(ring as f32 * RING_STEP) * amount)
}

pub fn bands(pulse: &Pulse, amount: f32) -> [f32; BANDS] {
    let amount = share(amount);
    std::array::from_fn(|band| pulse.band(band, 0.0) * amount)
}

fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

pub fn share(value: f32) -> f32 {
    finite(value).clamp(0.0, 1.0)
}

/// How much of the relief is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Rung {
    #[default]
    Fine,
    Coarse,
    /// Also without smooth edges.
    Plain,
}

impl Rung {
    pub fn blocks(self) -> u32 {
        match self {
            Rung::Fine => BLOCKS,
            Rung::Coarse | Rung::Plain => BLOCKS / 2,
        }
    }

    /// Per pixel, 0 without multisampling.
    pub fn samples(self) -> i32 {
        match self {
            Rung::Fine | Rung::Coarse => 4,
            Rung::Plain => 0,
        }
    }

    pub fn lower(self) -> Option<Rung> {
        match self {
            Rung::Fine => Some(Rung::Coarse),
            Rung::Coarse => Some(Rung::Plain),
            Rung::Plain => None,
        }
    }

    fn higher(self) -> Rung {
        match self {
            Rung::Fine | Rung::Coarse => Rung::Fine,
            Rung::Plain => Rung::Coarse,
        }
    }
}

/// Gaps longer than these, in seconds, are late, or a pause that says nothing about the card.
const LATE: f32 = 0.022;
const PAUSE: f32 = 1.0;
/// As many as [`Ladder::late`] has bits for.
const GAPS: u32 = 120;
/// How long a rung has to hold after it was tried again, in seconds.
const PROOF: f64 = 10.0;
pub const RETRY: f64 = 300.0;
pub const LONGEST_RETRY: f64 = 3600.0;

/// Parts of what OpenGL calls a renderer without a graphics card, in lower case. Windows' own "GDI Generic" is
/// missing: it has OpenGL 1.1, with which egui does not start.
const SOFTWARE: [&str; 7] = [
    "llvmpipe",
    "softpipe",
    "swrast",
    "software rasterizer",
    "swiftshader",
    "apple software renderer",
    "microsoft basic render driver",
];

pub fn is_software(renderer: &str) -> bool {
    let renderer = renderer.to_lowercase();
    SOFTWARE.iter().any(|name| renderer.contains(name))
}

/// Which rung this graphics card can draw in time.
#[derive(Default)]
pub struct Ladder {
    rung: Rung,
    /// Errors allow nothing better.
    best: Rung,
    /// Where late frames alone have led.
    in_time: Rung,
    is_flat: bool,
    /// There is no graphics card behind this window.
    is_software: bool,
    /// The last gaps, a 1 for a late one, and how many there are.
    late: u128,
    gaps: u32,
    stepped_down: f64,
    /// Since when a better rung is on trial.
    tried: Option<f64>,
    /// The trials in a row that a rung did not hold.
    lost: i32,
}

impl Ladder {
    /// `None`: the cover stands flat.
    pub fn rung(&self) -> Option<Rung> {
        (!self.is_flat).then_some(self.rung)
    }

    /// The gap before a frame that was asked for 1/60 s after the last one, at `now` seconds.
    pub fn note(&mut self, gap: f32, now: f64) {
        if !(0.0..=PAUSE).contains(&gap) {
            return;
        }
        self.late = (self.late << 1 | u128::from(gap > LATE)) & ((1 << GAPS) - 1);
        self.gaps = (self.gaps + 1).min(GAPS);
        if self.gaps < GAPS {
            return;
        }
        // the median is late
        if self.late.count_ones() > GAPS / 2 {
            if let Some(lower) = self.rung.lower() {
                self.step_to(lower, "frames come too late");
                self.in_time = lower;
                self.stepped_down = now;
                if self.tried.take().is_some() {
                    self.lost += 1;
                }
            }
            self.forget_gaps();
        } else if self.tried.is_some_and(|since| now - since >= PROOF) {
            self.tried = None;
            self.lost = 0;
            self.in_time = if self.rung == self.best { Rung::Fine } else { self.rung };
        }
    }

    /// The target was incomplete, or OpenGL reported an error.
    pub fn failed(&mut self) {
        match self.rung.lower() {
            Some(lower) => self.step_to(lower, "it could not be drawn"),
            None if self.is_flat => {}
            None => {
                log::info!("the relief goes from {:?} to a flat cover: it could not be drawn", self.rung);
                self.is_flat = true;
            }
        }
        self.best = self.rung;
        self.tried = None;
        self.forget_gaps();
    }

    /// The detail view opens.
    pub fn opened(&mut self, now: f64) {
        self.forget_gaps();
        let wait = (RETRY * 2.0_f64.powi(self.lost)).min(LONGEST_RETRY);
        if self.tried.is_some() {
            self.tried = Some(now);
        } else if self.rung != self.best && now - self.stepped_down >= wait {
            self.step_to(self.rung.higher(), "another try");
            self.tried = Some(now);
        }
    }

    /// A software renderer could draw finer blocks in time, but takes several cores for them.
    pub fn stay_plain(&mut self, renderer: &str) {
        log::info!("the relief starts at Plain: {renderer} is a software renderer");
        *self = Self { rung: Rung::Plain, best: Rung::Plain, is_software: true, ..Self::default() };
    }

    /// For the next window, whose clock starts at 0. It has an OpenGL context of its own, so what went wrong in
    /// this one says nothing about it.
    pub fn in_new_window(mut self) -> Self {
        if self.is_software {
            return Self::default();
        }
        // `failed` ends a trial, so one that still runs is free of errors
        if self.tried.is_none() {
            self.rung = self.in_time;
        }
        self.best = Rung::Fine;
        self.is_flat = false;
        self.stepped_down = 0.0;
        self.tried = self.tried.map(|_| 0.0);
        self.forget_gaps();
        self
    }

    fn step_to(&mut self, rung: Rung, why: &str) {
        log::info!("the relief goes from {:?} to {rung:?}: {why}", self.rung);
        self.rung = rung;
    }

    fn forget_gaps(&mut self) {
        self.late = 0;
        self.gaps = 0;
    }
}

/// One cover in the window, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cover {
    pub center: Pos2,
    /// Its side when it stands flat.
    pub size: f32,
    /// In a row.
    pub blocks: u32,
    /// From 0 to 1, a cover that is tilted is drawn smaller.
    pub tilt: f32,
    pub pitch: f32,
    pub yaw: f32,
    /// How much of their height the blocks have, from 0 to 1.
    pub rise: f32,
}

pub struct Scene {
    pub window: Vec2,
    /// From where to where the relief's own area reaches down the window. The covers stay below its top.
    pub area: Rangef,
    /// The place in the middle of the view, counted from the current song: 0 at rest.
    pub focus: f32,
    /// As in [`crate::timeline::View::closeness`] and [`crate::timeline::View::far`].
    pub closeness: f32,
    pub far: f32,
    /// The pointer in the window, from -1 to 1.
    pub mouse: Vec2,
    pub time: f64,
}

/// Of the window's height.
const MIDDLE: f32 = 0.365;
/// Of its size, what a cover has when it stands flat, and what of that when it stands beside the middle.
const FLAT: f32 = 0.84;
const BESIDE: f32 = 0.75;
/// A neighbour that shows less than this at the window's edge, in points, looks like a fault.
const LEAST_SEEN: f32 = 24.0;
/// How high the highest blocks are in a window that is too low for more.
const LOW: f32 = 0.42;

/// What a window that is too low for the cover leaves of it.
struct Room {
    /// Of its size.
    shrink: f32,
    /// Of the height of its blocks.
    height: f32,
    /// The turn and the block height with which it has to stay below the top of its area.
    pitch: f32,
    yaw: f32,
    block: f32,
}

impl Room {
    fn new(window: Vec2, area: Rangef, size: f32) -> Self {
        let middle = Pos2::new(window.x / 2.0, MIDDLE * window.y);
        let block = block_height(0.5, 0.5, 0.5);
        let usual = Self { shrink: 1.0, height: 1.0, pitch: 0.84, yaw: 0.5, block };
        let over = area.min - usual.bounds(middle, size, 1.0, 0.0).top();
        // where it does not fit in its usual turn, no mouse and no beat may bring it above the top either
        let low = if over > 0.0 { smoothstep(0.0, 0.02 * window.y, over) } else { 0.0 };
        let block = lerp(block..=LOW, low);
        let height = lerp(1.0..=LOW / block_height(1.0, 1.0, 1.0), low);
        let room = Self { height, pitch: lerp(0.84..=0.74, low), yaw: lerp(0.5..=0.92, low), block, ..usual };
        let shrink = [0.0, 1.0].map(|rise| {
            let bounds = room.bounds(middle, size * lerp(FLAT..=1.0, rise), rise, 0.0);
            let free = bounds.bottom().max(area.max) - area.min;
            if free < bounds.height() { (free / bounds.height()).max(0.0) } else { 1.0 }
        });
        Self { shrink: shrink[0].min(shrink[1]), ..room }
    }

    fn bounds(&self, center: Pos2, size: f32, rise: f32, far: f32) -> Rect {
        let tilt = tilt(rise, far);
        // it is highest when it stands on a corner
        let (pitch, yaw) = (tilt * self.pitch, (tilt * lerp(self.yaw..=0.42, far)).min(FRAC_PI_4));
        Cover { center, size, blocks: 2, tilt, pitch, yaw, rise }.bounds_up_to(self.block)
    }
}

fn tilt(rise: f32, far: f32) -> f32 {
    rise.max(far * 0.85)
}

/// Where the cover `away` places from the current one stands. `rise` also tilts it. `on_axis` is its place
/// on the queue level: the middle of its song and how wide that is.
pub fn cover(scene: &Scene, away: f32, rise: f32, on_axis: Option<(f32, f32)>, rung: Rung) -> Cover {
    let window = Vec2::new(finite(scene.window.x), finite(scene.window.y)).max(Vec2::ZERO);
    let mouse = Vec2::new(finite(scene.mouse.x), finite(scene.mouse.y)).clamp(Vec2::splat(-1.0), Vec2::splat(1.0));
    let (far, rise) = (share(scene.far), share(rise));
    let beside = finite(away - scene.focus);

    let area = Rangef::new(finite(scene.area.min), finite(scene.area.max));
    let whole = (0.57 * window.y).min(0.42 * window.x);
    let room = Room::new(window, area, whole);
    let whole = whole * room.shrink;

    let near = 0.62 * window.x;
    let seen = window.x / 2.0 + whole * FLAT * BESIDE / 2.0 - near;
    let near = if (0.0..LEAST_SEEN).contains(&seen) { near + seen } else { near };
    let gap = lerp(near..=0.95 * window.x, smoothstep(0.0, 1.0, share(scene.closeness)));
    let x = window.x / 2.0 + beside * gap;
    let size = whole * lerp(FLAT..=1.0, rise) * lerp(1.0..=BESIDE, beside.abs().min(1.0));
    let (x, size) = match on_axis {
        Some((middle, width)) => {
            let on_queue = (0.92 * finite(width).max(0.0)).min(0.34 * window.y);
            (lerp(x..=finite(middle), far), lerp(size..=on_queue, far))
        }
        None => (x, size),
    };

    let tilt = tilt(rise, far);
    let sway = finite((scene.time * 0.13).sin() as f32) * 0.1;
    let mut center = Pos2::new(finite(x), window.y * lerp(MIDDLE..=0.45, far));
    center.y += (area.min - room.bounds(center, size, rise, far).top()).max(0.0);
    Cover {
        center,
        size,
        blocks: if rise > 0.02 { rung.blocks() } else { 2 },
        tilt,
        pitch: tilt * (0.84 + mouse.y * 0.1),
        yaw: tilt * lerp(0.5 + mouse.x * 0.32 + sway..=0.42, far),
        rise: rise * room.height,
    }
}

impl Cover {
    /// Nothing of the cover, with blocks as high as they can be, lies beyond.
    pub fn bounds(&self) -> Rect {
        self.bounds_up_to(block_height(1.0, 1.0, 1.0))
    }

    /// Where it takes the mouse: with blocks of middling height, as there is mostly nothing above those.
    pub fn body(&self) -> Rect {
        self.bounds_up_to(block_height(0.5, 0.5, 0.5))
    }

    /// Whether it is seen there, with blocks as high as in [`Self::body`].
    pub fn contains(&self, at: Pos2) -> bool {
        let top = block_height(0.5, 0.5, 0.5) * self.rise;
        let corner = |x: f32, y: f32, z: f32| self.center + self.project([x, y, z]);
        let around = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        let floor = around.map(|(x, y)| corner(x, y, 0.0));
        let roof = around.map(|(x, y)| corner(x, y, top));
        let is_in = |face: [Pos2; 4]| {
            let sides = [0, 1, 2, 3].map(|i| {
                let (along, to) = (face[(i + 1) % 4] - face[i], at - face[i]);
                along.x * to.y - along.y * to.x
            });
            sides.iter().all(|side| *side > 0.0) || sides.iter().all(|side| *side < 0.0)
        };
        let wall = |i: usize| [floor[i], floor[(i + 1) % 4], roof[(i + 1) % 4], roof[i]];
        is_in(floor) || is_in(roof) || (0..4).any(|i| is_in(wall(i)))
    }

    /// Where a place on the cover is seen, which goes from -1 to 1. `y` points up.
    pub fn place(&self, x: f32, y: f32) -> Pos2 {
        self.center + self.project([x, y, 0.0])
    }

    pub fn laid_flat(self) -> Self {
        Self { tilt: 0.0, pitch: 0.0, yaw: 0.0, rise: 0.0, ..self }
    }

    fn bounds_up_to(&self, height: f32) -> Rect {
        let top = height * self.rise;
        let mut bounds = Rect::NOTHING;
        for corner in 0..8 {
            let side = |bit: u32| if corner >> bit & 1 == 0 { -1.0 } else { 1.0 };
            let z = if corner >> 2 == 0 { 0.0 } else { top };
            bounds.extend_with(self.center + self.project([side(0), side(1), z]));
        }
        bounds
    }

    /// How far from the center a place on the cover is seen, in points. The cover goes from -1 to 1, and
    /// `y` and `z` point up. The shader of [`crate::relief_gl`] does the same.
    fn project(&self, [x, y, z]: [f32; 3]) -> Vec2 {
        let ((sin, cos), (sin_pitch, cos_pitch)) = (self.yaw.sin_cos(), self.pitch.sin_cos());
        let (x, y) = (x * cos - y * sin, x * sin + y * cos);
        let up = y * cos_pitch + z * sin_pitch;
        let depth = CAMERA + y * sin_pitch - z * cos_pitch;
        Vec2::new(x, -up) * self.scale() / depth
    }

    /// The points that 1 has at a distance of 1 from the eye.
    pub fn scale(&self) -> f32 {
        CAMERA * self.size / 2.0 / lerp(1.0..=1.16, self.tilt)
    }
}

/// The pixels of the target for a box of this size, and how much smaller it is drawn.
pub fn target(box_pixels: [u32; 2]) -> ([u32; 2], f32) {
    if box_pixels.contains(&0) {
        return ([1, 1], 1.0);
    }
    let [width, height] = box_pixels.map(f64::from);
    let shrink = (f64::from(MOST_PIXELS) / (width * height)).sqrt();
    if shrink >= 1.0 {
        return (box_pixels, 1.0);
    }
    let width = ((width * shrink) as u32).clamp(1, MOST_PIXELS);
    let height = ((height * shrink) as u32).clamp(1, MOST_PIXELS / width);
    ([width.min(MOST_PIXELS / height), height], shrink as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LATE: f32 = 0.030;
    const GOOD: f32 = 1.0 / 60.0;

    fn scene(width: f32, height: f32) -> Scene {
        let window = Vec2::new(width, height);
        Scene { window, area: Rangef::new(0.0, height), focus: 0.0, closeness: 1.0, far: 0.0, mouse: Vec2::ZERO, time: 0.0 }
    }

    /// Frames with this gap, the last of them at the time that is answered.
    fn frames(ladder: &mut Ladder, count: usize, gap: f32, from: f64) -> f64 {
        let mut now = from;
        for _ in 0..count {
            now += f64::from(gap);
            ladder.note(gap, now);
        }
        now
    }

    #[test]
    fn blocks_follow_the_spec() {
        assert_eq!(block_height(0.0, 0.0, 0.0), 0.03);
        // 0.03 + 0.4 · 1.3 + 0.36
        assert!((block_height(1.0, 1.0, 1.0) - 0.91).abs() < 1e-6);
        assert!((block_height(0.5, 1.0, 0.5) - 0.44).abs() < 1e-6);
    }

    #[test]
    fn the_rings_run_outwards_over_077_seconds() {
        let mut pulse = Pulse::default();
        for step in 0..=100 {
            let at = f64::from(step) * 0.01;
            pulse.put(at, if step == 60 { 1.0 } else { 0.0 }, [0.0; BANDS]);
        }
        let rings = rings(&pulse, 1.0);
        let loudest = (0..RINGS).max_by(|a, b| rings[*a].total_cmp(&rings[*b]));
        assert_eq!(loudest, Some(25), "{rings:?}");
        assert!((RING_STEP * RINGS as f32 - 0.77).abs() < 0.01);
    }

    #[test]
    fn calm_leaves_the_blocks_at_rest() {
        let mut pulse = Pulse::default();
        pulse.put(1.0, 1.0, [1.0; BANDS]);
        assert!(rings(&pulse, 1.0)[0] == 1.0 && bands(&pulse, 0.5) == [0.5; BANDS]);
        for amount in [0.0, f32::NAN] {
            assert_eq!((rings(&pulse, amount), bands(&pulse, amount)), ([0.0; RINGS], [0.0; BANDS]));
        }
    }

    #[test]
    fn a_paused_cover_stands_flat() {
        let paused = Scene { mouse: Vec2::new(1.0, -1.0), time: 7.0, ..scene(1440.0, 900.0) };
        let cover = cover(&paused, 0.0, 0.0, None, Rung::Fine);
        assert_eq!((cover.pitch, cover.yaw, cover.blocks), (0.0, 0.0, 2));
        let square = Rect::from_center_size(cover.center, Vec2::splat(cover.size));
        let bounds = cover.bounds();
        assert!((bounds.min - square.min).length() < 0.01 && (bounds.max - square.max).length() < 0.01, "{bounds} {square}");
    }

    #[test]
    fn a_neighbour_stands_flat_while_music_plays() {
        for closeness in [0.0, 1.0] {
            let scene = Scene { closeness, mouse: Vec2::new(1.0, -1.0), time: 7.0, ..scene(1440.0, 900.0) };
            assert!(cover(&scene, 0.0, 1.0, None, Rung::Fine).pitch > 0.7);
            for away in [-1.0, 1.0] {
                let neighbour = cover(&scene, away, 0.0, None, Rung::Fine);
                assert_eq!((neighbour.pitch, neighbour.yaw), (0.0, 0.0), "{away} at {closeness}");
            }
        }
        let queue = Scene { closeness: 0.0, far: 1.0, ..scene(1440.0, 900.0) };
        let [before, current, after] = [-1.0, 0.0, 1.0].map(|away| cover(&queue, away, 0.0, Some((700.0, 100.0)), Rung::Fine));
        assert!(current.pitch > 0.7);
        assert_eq!([before, after].map(|cover| (cover.pitch, cover.yaw)), [(current.pitch, current.yaw); 2]);
    }

    #[test]
    fn a_playing_cover_is_tilted_and_turns_with_the_mouse() {
        let still = cover(&scene(1440.0, 900.0), 0.0, 1.0, None, Rung::Fine);
        assert!((still.pitch - 0.84).abs() < 1e-6 && (still.yaw - 0.5).abs() < 1e-6);
        assert_eq!((still.center, still.blocks), (Pos2::new(720.0, 0.365 * 900.0), 88));
        assert!((still.size - 513.0).abs() < 1e-3, "{}", still.size);
        let turned = cover(&Scene { mouse: Vec2::new(1.0, 1.0), ..scene(1440.0, 900.0) }, 0.0, 1.0, None, Rung::Coarse);
        assert!((turned.pitch - 0.94).abs() < 1e-6 && (turned.yaw - 0.82).abs() < 1e-6 && turned.blocks == 44);
    }

    #[test]
    fn the_bounds_hold_every_block() {
        for (x, y) in [(-1.0, -1.0), (0.0, 0.0), (1.0, 1.0), (1.0, -1.0)] {
            for (far, rise) in [(0.0, 1.0), (0.0, 0.4), (1.0, 0.0), (0.5, 1.0)] {
                let scene = Scene { mouse: Vec2::new(x, y), far, time: 12.0, ..scene(1440.0, 900.0) };
                let cover = cover(&scene, 0.0, rise, Some((400.0, 150.0)), Rung::Fine);
                let bounds = cover.bounds().expand(0.01);
                for step in 0..11 * 11 * 3 {
                    let [a, b, c] = [step % 11, step / 11 % 11, step / 121].map(|part| part as f32);
                    let place = [a / 5.0 - 1.0, b / 5.0 - 1.0, c / 2.0 * block_height(1.0, 1.0, 1.0) * rise];
                    let point = cover.center + cover.project(place);
                    assert!(bounds.contains(point), "{point} {bounds} {cover:?}");
                }
            }
        }
    }

    #[test]
    fn the_mouse_finds_the_cover_and_not_the_room_above_it() {
        let playing = cover(&scene(1440.0, 900.0), 0.0, 1.0, None, Rung::Fine);
        let (body, bounds) = (playing.body(), playing.bounds());
        assert!(bounds.contains_rect(body) && body.top() > bounds.top() + 60.0, "{body} {bounds}");
        assert!(body.contains(playing.center) && body.width() > playing.size);
        let paused = cover(&scene(1440.0, 900.0), 0.0, 0.0, None, Rung::Fine);
        assert_eq!(paused.body(), paused.bounds());
    }

    #[test]
    fn a_neighbour_is_seen_well_or_not_at_all() {
        for (width, height) in [(1440.0, 900.0), (700.0, 500.0), (640.0, 1200.0), (480.0, 300.0), (480.0, 2160.0), (2160.0, 3840.0)] {
            for closeness in [0.0, 1.0] {
                for away in [-1.0, 1.0] {
                    let scene = Scene { closeness, ..scene(width, height) };
                    let bounds = cover(&scene, away, 0.0, None, Rung::Fine).bounds();
                    let seen = bounds.intersect(Rect::from_min_size(Pos2::ZERO, scene.window)).width().max(0.0);
                    assert!(seen < 0.01 || seen >= 24.0 && seen < 0.5 * bounds.width(), "{seen} in {width} × {height} at {closeness}");
                }
            }
        }
    }

    #[test]
    fn a_neighbour_glides_out_without_a_jump() {
        let at = |focus: f32| cover(&Scene { closeness: 0.0, focus, ..scene(700.0, 500.0) }, 1.0, 0.0, None, Rung::Fine).center.x;
        let steps: Vec<f32> = (0..100_u8).map(|step| at(f32::from(step) / 100.0) - at(f32::from(step + 1) / 100.0)).collect();
        assert!(steps.iter().all(|step| (step - steps[0]).abs() < 0.01), "{steps:?}");
        assert_eq!(at(1.0), 350.0);
    }

    /// Windows with the areas of their relief in Flood.
    const LOW_WINDOWS: [(f32, f32, Rangef); 6] = [
        (480.0, 300.0, Rangef { min: 56.0, max: 157.0 }),
        (640.0, 400.0, Rangef { min: 82.0, max: 218.0 }),
        (720.0, 300.0, Rangef { min: 78.0, max: 145.0 }),
        (700.0, 500.0, Rangef { min: 86.0, max: 291.0 }),
        (960.0, 600.0, Rangef { min: 90.0, max: 364.0 }),
        (1280.0, 720.0, Rangef { min: 94.8, max: 451.6 }),
    ];

    #[test]
    fn in_a_low_window_the_cover_stays_below_the_top_of_its_area() {
        for (width, height, area) in LOW_WINDOWS {
            let (mut last, mut at) = (None, 0.0);
            for step in 0..=100_u8 {
                let rise = f32::from(step) / 100.0;
                let resting = cover(&Scene { area, ..scene(width, height) }, 0.0, rise, None, Rung::Fine);
                let size = resting.size / lerp(FLAT..=1.0, rise);
                assert!((size - *last.get_or_insert(size)).abs() < 0.01, "{width} × {height}: its size jumps at {rise}");
                assert!(step == 0 || (resting.center.y - at).abs() < 0.012 * height, "{width} × {height}: it jumps at {rise}");
                at = resting.center.y;
                assert!(rise > 0.0 || resting.bounds().top() > area.min - 0.01, "{width} × {height}");
                for (x, y) in [(0.0, 0.0), (1.0, -1.0), (-1.0, -1.0), (0.6, -1.0), (1.0, 1.0)] {
                    let scene = Scene { area, mouse: Vec2::new(x, y), time: 12.0, ..scene(width, height) };
                    let top = cover(&scene, 0.0, rise, None, Rung::Fine).bounds().top();
                    assert!(width > 900.0 || top > area.min - 0.5, "{width} × {height}, {rise}, {x} {y}: {top} above {}", area.min);
                }
            }
        }
    }

    #[test]
    fn a_window_with_room_changes_nothing() {
        for (width, height, top) in [(1440.0, 900.0, 111.6), (1920.0, 1080.0, 133.9), (3840.0, 2160.0, 182.4)] {
            for (rise, area) in [0.0, 1.0].into_iter().zip([Rangef::new(top, 0.6 * height); 2]) {
                let covers = [Rangef::new(0.0, height), area].map(|area| cover(&Scene { area, ..scene(width, height) }, 0.0, rise, None, Rung::Fine));
                assert_eq!(covers[0], covers[1], "{width} × {height}, {rise}");
            }
        }
    }

    #[test]
    fn a_neighbour_glides_into_the_middle() {
        let middle = |focus: f32| cover(&Scene { focus, ..scene(1440.0, 900.0) }, 1.0, 0.0, None, Rung::Fine);
        assert_eq!(middle(1.0).center.x, 720.0);
        assert!(middle(0.0).center.x > middle(0.5).center.x);
        assert!((middle(0.0).size / middle(1.0).size - 0.75).abs() < 1e-6);
    }

    #[test]
    fn on_the_queue_level_a_cover_stands_over_its_song() {
        let queue = Scene { far: 1.0, closeness: 0.0, ..scene(1440.0, 900.0) };
        let short = cover(&queue, 3.0, 0.0, Some((900.0, 100.0)), Rung::Fine);
        assert_eq!((short.center, short.blocks), (Pos2::new(900.0, 0.45 * 900.0), 2));
        assert!((short.size - 92.0).abs() < 1e-3 && (short.pitch - 0.85 * 0.84).abs() < 1e-6);
        assert!((cover(&queue, 3.0, 0.0, Some((900.0, 700.0)), Rung::Fine).size - 306.0).abs() < 1e-3);
    }

    #[test]
    fn a_cover_is_where_it_is_seen() {
        let queue = Scene { far: 1.0, closeness: 0.0, ..scene(1440.0, 900.0) };
        for rise in [0.0, 1.0] {
            let cover = cover(&queue, 0.0, rise, Some((700.0, 200.0)), Rung::Fine);
            for (x, y) in [(0.0, 0.0), (0.98, 0.98), (-0.98, 0.98), (0.98, -0.98), (-0.98, -0.98)] {
                assert!(cover.contains(cover.place(x, y)), "{x}, {y}, risen {rise}");
            }
            for (x, y) in [(1.03, 0.0), (0.0, -1.03), (-1.03, 0.0)] {
                assert!(!cover.contains(cover.place(x, y)) || rise > 0.0, "{x}, {y}");
            }
            let body = cover.body();
            assert!([body.left_top(), body.right_top(), body.left_bottom(), body.right_bottom()].iter().all(|corner| !cover.contains(*corner)));
            assert_eq!(cover.contains(pos_above(&cover)), rise > 0.0, "its blocks are part of it");
        }
        let flat = cover(&queue, 0.0, 1.0, Some((700.0, 200.0)), Rung::Fine).laid_flat();
        assert!((flat.body().width() - flat.size).abs() < 1e-3 && flat.contains(flat.body().right_top() + Vec2::new(-1.0, 1.0)));
    }

    /// A little higher than the highest corner of its floor.
    fn pos_above(cover: &Cover) -> Pos2 {
        cover.place(1.0, 1.0) - Vec2::new(0.0, 5.0)
    }

    #[test]
    fn the_relief_fits_low_and_narrow_windows() {
        for (width, height) in [(480.0, 300.0), (300.0, 900.0), (1800.0, 640.0)] {
            for rise in [0.0, 0.5, 1.0] {
                let size = cover(&scene(width, height), 0.0, rise, None, Rung::Fine).size;
                assert!(size > 0.0 && size <= (0.57 * height).min(0.42 * width), "{size} in {width} × {height}");
            }
        }
    }

    #[test]
    fn nonsense_never_reaches_the_card() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let area = Rangef::new(bad, bad);
            let scene = Scene { window: Vec2::splat(bad), area, focus: bad, closeness: bad, far: bad, mouse: Vec2::splat(bad), time: f64::from(bad) };
            let cover = cover(&scene, bad, bad, Some((bad, bad)), Rung::Fine);
            let values = [cover.center.x, cover.center.y, cover.size, cover.tilt, cover.pitch, cover.yaw, cover.rise];
            assert!(values.iter().all(|value| value.is_finite()) && cover.bounds().is_finite(), "{cover:?}");
        }
        assert_eq!(cover(&scene(0.0, 0.0), 0.0, 1.0, None, Rung::Fine).size, 0.0);
    }

    #[test]
    fn the_target_is_never_larger_than_allowed() {
        let ([width, height], shrink) = target([4000, 3000]);
        assert!(width * height <= MOST_PIXELS && width * height > MOST_PIXELS / 100 * 99);
        assert!((width as f32 / height as f32 - 4.0 / 3.0).abs() < 0.002);
        assert!((shrink - width as f32 / 4000.0).abs() < 0.001);
        assert_eq!(target([800, 600]), ([800, 600], 1.0));
        assert_eq!(target([0, 600]).0, [1, 1]);
        assert_eq!(target([600, 0]).0, [1, 1]);
        for size in [[u32::MAX, 1], [1, u32::MAX], [u32::MAX, u32::MAX]] {
            let [width, height] = target(size).0;
            assert!(width > 0 && height > 0 && u64::from(width) * u64::from(height) <= u64::from(MOST_PIXELS));
        }
    }

    #[test]
    fn the_rungs_go_down_to_plain_blocks() {
        let all = [Rung::Fine, Rung::Coarse, Rung::Plain].map(|rung| (rung.blocks(), rung.samples(), rung.lower()));
        assert_eq!(all, [(88, 4, Some(Rung::Coarse)), (44, 4, Some(Rung::Plain)), (44, 0, None)]);
    }

    #[test]
    fn late_frames_step_down_once() {
        let mut ladder = Ladder::default();
        let now = frames(&mut ladder, 119, LATE, 0.0);
        assert_eq!(ladder.rung(), Some(Rung::Fine));
        let now = frames(&mut ladder, 1, LATE, now);
        assert_eq!(ladder.rung(), Some(Rung::Coarse));
        let now = frames(&mut ladder, 119, LATE, now);
        assert_eq!(ladder.rung(), Some(Rung::Coarse));
        frames(&mut ladder, 121, LATE, now);
        assert_eq!(ladder.rung(), Some(Rung::Plain));

        for gap in [GOOD, 0.020] {
            let mut ladder = Ladder::default();
            let now = frames(&mut ladder, 100, gap, 0.0);
            let now = frames(&mut ladder, 1, 2.0, now);
            frames(&mut ladder, 500, gap, now);
            assert_eq!(ladder.rung(), Some(Rung::Fine));
        }
    }

    #[test]
    fn very_slow_frames_step_down_too() {
        for gap in [0.21, 0.5, 1.0] {
            let mut ladder = Ladder::default();
            let now = frames(&mut ladder, 120, gap, 0.0);
            assert_eq!(ladder.rung(), Some(Rung::Coarse), "{gap}");
            frames(&mut ladder, 120, gap, now);
            assert_eq!(ladder.rung(), Some(Rung::Plain), "{gap}");
        }
    }

    thread_local! {
        static LOGGED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    struct Kept;

    impl log::Log for Kept {
        fn enabled(&self, about: &log::Metadata) -> bool {
            about.target() == "oxytide::relief"
        }

        fn log(&self, record: &log::Record) {
            if self.enabled(record.metadata()) {
                LOGGED.with_borrow_mut(|lines| lines.push(record.args().to_string()));
            }
        }

        fn flush(&self) {}
    }

    #[test]
    fn each_step_is_logged_once() {
        log::set_logger(&Kept).expect("no other test has a logger");
        log::set_max_level(log::LevelFilter::Info);
        let mut ladder = Ladder::default();
        let now = frames(&mut ladder, 1000, LATE, 0.0);
        ladder.opened(now + RETRY);
        ladder.opened(now + RETRY + 1.0);
        for _ in 0..4 {
            ladder.failed();
        }
        // the window can close because the app ends
        let _ = ladder.in_new_window();
        let lines = LOGGED.take();
        let steps = ["from Fine to Coarse", "from Coarse to Plain", "from Plain to Coarse", "from Coarse to Plain", "from Plain to a flat cover"];
        assert!(lines.len() == steps.len() && lines.iter().zip(steps).all(|(line, step)| line.contains(step)), "{lines:?}");
    }

    #[test]
    fn a_pause_and_a_few_late_frames_do_not_count() {
        let mut ladder = Ladder::default();
        for _ in 0..200 {
            ladder.note(2.0, 1.0);
            ladder.note(f32::NAN, 1.0);
        }
        assert_eq!(ladder.rung(), Some(Rung::Fine));
        for _ in 0..20 {
            frames(&mut ladder, 50, LATE, 1.0);
            frames(&mut ladder, 70, GOOD, 1.0);
        }
        assert_eq!(ladder.rung(), Some(Rung::Fine));
    }

    #[test]
    fn a_busy_moment_does_not_cost_the_blocks_for_the_day() {
        let mut ladder = Ladder::default();
        for _ in 0..120 {
            ladder.note(LATE, 0.0);
        }
        assert_eq!(ladder.rung(), Some(Rung::Coarse));
        ladder.opened(100.0);
        assert_eq!(ladder.rung(), Some(Rung::Coarse));
        ladder.opened(301.0);
        assert_eq!(ladder.rung(), Some(Rung::Fine));
        frames(&mut ladder, 1200, GOOD, 301.0);
        assert_eq!(ladder.rung(), Some(Rung::Fine));
    }

    /// Late at `now`, until it is a rung lower.
    fn fall(ladder: &mut Ladder, gap: f32, now: f64) -> f64 {
        let mut now = now;
        for _ in 0..120 {
            if ladder.rung() == Some(Rung::Fine) {
                now = frames(ladder, 1, gap, now);
            }
        }
        assert_eq!(ladder.rung(), Some(Rung::Coarse));
        now
    }

    /// Opens after `wait` seconds, and a second before.
    fn retry(ladder: &mut Ladder, wait: f64, now: f64) -> f64 {
        ladder.opened(now + wait - 1.0);
        assert_eq!(ladder.rung(), Some(Rung::Coarse), "sooner than {wait}");
        ladder.opened(now + wait);
        assert_eq!(ladder.rung(), Some(Rung::Fine), "not after {wait}");
        now + wait
    }

    #[test]
    fn a_weak_card_is_tried_less_and_less_often() {
        // the frames of the slower ones fill more than ten seconds before anything is known of them
        for gap in [LATE, 0.15, 0.9] {
            let mut ladder = Ladder::default();
            let mut now = fall(&mut ladder, gap, 0.0);
            for wait in [300.0, 600.0, 1200.0, 2400.0, 3600.0, 3600.0] {
                now = retry(&mut ladder, wait, now);
                now = fall(&mut ladder, gap, now);
            }
        }
    }

    #[test]
    fn a_rung_that_holds_is_tried_soon_again() {
        let mut ladder = Ladder::default();
        let now = fall(&mut ladder, LATE, 0.0);
        let now = retry(&mut ladder, RETRY, now);
        let now = fall(&mut ladder, LATE, now);
        let now = retry(&mut ladder, 2.0 * RETRY, now);
        let now = frames(&mut ladder, 660, GOOD, now);
        let now = fall(&mut ladder, LATE, now);
        retry(&mut ladder, RETRY, now);
    }

    #[test]
    fn a_short_look_does_not_prove_a_rung() {
        let mut ladder = Ladder::default();
        let now = fall(&mut ladder, LATE, 0.0);
        let now = retry(&mut ladder, RETRY, now);
        frames(&mut ladder, 30, GOOD, now);
        ladder.opened(now + 60.0);
        let now = fall(&mut ladder, LATE, now + 60.0);
        retry(&mut ladder, 2.0 * RETRY, now);
    }

    #[test]
    fn one_rung_is_tried_at_a_time() {
        let mut ladder = Ladder::default();
        let now = frames(&mut ladder, 240, LATE, 0.0);
        assert_eq!(ladder.rung(), Some(Rung::Plain));
        for second in [0.0, 1.0, 400.0] {
            ladder.opened(now + RETRY + second);
            assert_eq!(ladder.rung(), Some(Rung::Coarse), "after {second}");
        }
        let now = frames(&mut ladder, 660, GOOD, now + RETRY + 400.0);
        ladder.opened(now);
        assert_eq!(ladder.rung(), Some(Rung::Fine));
    }

    #[test]
    fn a_weak_card_stays_one_in_a_new_window() {
        let mut ladder = Ladder::default();
        fall(&mut ladder, LATE, 5000.0);
        let mut ladder = ladder.in_new_window();
        let now = retry(&mut ladder, RETRY, 0.0);
        fall(&mut ladder, LATE, now);
        let mut ladder = ladder.in_new_window();
        retry(&mut ladder, 2.0 * RETRY, 0.0);

        // the window closes in the middle of a trial
        let mut ladder = ladder.in_new_window();
        ladder.opened(1.0);
        assert_eq!(ladder.rung(), Some(Rung::Fine));
        let now = fall(&mut ladder, LATE, 1.0);
        retry(&mut ladder, 4.0 * RETRY, now);
    }

    #[test]
    fn a_software_renderer_is_known_by_its_name() {
        let software = [
            "llvmpipe (LLVM 19.1.7, 256 bits)",
            "zink Vulkan 1.4 (llvmpipe (LLVM 19.1.7, 256 bits) (MESA_LLVMPIPE))",
            "softpipe",
            "Software Rasterizer",
            "SWRAST",
            "ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero) (0x0000C0DE)), SwiftShader driver)",
            "Google SwiftShader",
            "Apple Software Renderer",
            "D3D12 (Microsoft Basic Render Driver)",
        ];
        for renderer in software {
            assert!(is_software(renderer), "{renderer}");
        }
        let cards = [
            "NVIDIA GeForce RTX 4090/PCIe/SSE2",
            "AMD Radeon Graphics (radeonsi, raphael_mendocino, LLVM 19.1.7, DRM 3.61)",
            "Mesa Intel(R) UHD Graphics 620 (KBL GT2)",
            "ANGLE (Intel, Intel(R) Iris(R) Xe Graphics Direct3D11 vs_5_0 ps_5_0)",
            "D3D12 (Intel(R) Iris(R) Xe Graphics)",
            "Apple M2",
            "",
        ];
        for renderer in cards {
            assert!(!is_software(renderer), "{renderer}");
        }
    }

    #[test]
    fn a_software_renderer_never_tries_finer_blocks() {
        let plain = || {
            let mut ladder = Ladder::default();
            ladder.stay_plain("llvmpipe");
            ladder
        };
        let mut ladder = plain();
        let mut now = 0.0;
        for gap in [GOOD, LATE] {
            now = frames(&mut ladder, 1000, gap, now) + LONGEST_RETRY;
            ladder.opened(now);
            assert_eq!(ladder.rung(), Some(Rung::Plain));
        }
        ladder.failed();
        assert_eq!(ladder.rung(), None, "an error leaves the flat cover");
        ladder.opened(now + LONGEST_RETRY);
        assert_eq!(ladder.rung(), None);

        // the renderer of the next window is judged anew
        let mut next = plain().in_new_window();
        assert_eq!(next.rung(), Some(Rung::Fine));
        next.stay_plain("llvmpipe");
        assert_eq!(next.rung(), Some(Rung::Plain));
        let mut weak = Ladder::default();
        fall(&mut weak, LATE, 0.0);
        let mut weak = weak.in_new_window();
        weak.stay_plain("llvmpipe");
        weak.opened(LONGEST_RETRY);
        assert_eq!(weak.rung(), Some(Rung::Plain));
    }

    #[test]
    fn a_new_window_forgets_errors_but_no_late_frames() {
        for errors in 1..=3 {
            let mut ladder = Ladder::default();
            for _ in 0..errors {
                ladder.failed();
            }
            assert_eq!(ladder.in_new_window().rung(), Some(Rung::Fine), "{errors}");
        }
        let mut ladder = Ladder::default();
        ladder.failed();
        frames(&mut ladder, 120, LATE, 5000.0);
        let mut ladder = ladder.in_new_window();
        ladder.opened(RETRY - 1.0);
        assert_eq!(ladder.rung(), Some(Rung::Plain));
        ladder.opened(RETRY);
        assert_eq!(ladder.rung(), Some(Rung::Coarse));
        let now = frames(&mut ladder, 660, GOOD, RETRY);
        ladder.opened(now);
        assert_eq!(ladder.rung(), Some(Rung::Fine), "no error stands in the way");
    }

    #[test]
    fn a_new_window_keeps_late_steps_that_errors_followed() {
        for errors in 1..=3 {
            let mut ladder = Ladder::default();
            frames(&mut ladder, 120, LATE, 5000.0);
            for _ in 0..errors {
                ladder.failed();
            }
            let mut ladder = ladder.in_new_window();
            assert_eq!(ladder.rung(), Some(Rung::Coarse), "{errors}");
            retry(&mut ladder, RETRY, 0.0);
            // an error in the trial says nothing about the frames
            ladder.failed();
            assert_eq!(ladder.in_new_window().rung(), Some(Rung::Coarse), "{errors}");
        }
    }

    #[test]
    fn a_new_window_forgets_late_steps_that_a_trial_took_back() {
        let mut ladder = Ladder::default();
        let now = fall(&mut ladder, LATE, 0.0) + RETRY;
        ladder.opened(now);
        frames(&mut ladder, 660, GOOD, now);
        ladder.failed();
        assert_eq!(ladder.in_new_window().rung(), Some(Rung::Fine));

        let mut ladder = Ladder::default();
        ladder.failed();
        let now = frames(&mut ladder, 120, LATE, 0.0) + RETRY;
        ladder.opened(now);
        frames(&mut ladder, 660, GOOD, now);
        assert_eq!(ladder.rung(), Some(Rung::Coarse));
        assert_eq!(ladder.in_new_window().rung(), Some(Rung::Fine), "only the error is left");
    }

    #[test]
    fn a_failed_target_steps_down_and_then_stands_flat() {
        let mut ladder = Ladder::default();
        for rung in [Some(Rung::Coarse), Some(Rung::Plain), None, None] {
            ladder.failed();
            assert_eq!(ladder.rung(), rung);
            ladder.opened(3700.0);
            assert_eq!(ladder.rung(), rung);
        }
    }

    #[test]
    fn late_frames_are_forgiven_only_as_far_as_errors_allow() {
        let mut ladder = Ladder::default();
        ladder.failed();
        frames(&mut ladder, 120, LATE, 0.0);
        assert_eq!(ladder.rung(), Some(Rung::Plain));
        ladder.opened(1000.0);
        assert_eq!(ladder.rung(), Some(Rung::Coarse));
        ladder.opened(9000.0);
        assert_eq!(ladder.rung(), Some(Rung::Coarse));
    }
}
