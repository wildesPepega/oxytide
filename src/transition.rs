//! Transitions between tracks: gapless playback, a fixed-length crossfade, or a mix made for the two songs.

pub mod edit;
mod mix;
pub mod own;

pub use mix::{as_planned, key_of, mix, sung, Side};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TransitionMode {
    /// Gapless: the next track starts the moment the current one ends.
    #[default]
    Off,
    /// A fixed-length crossfade at the end of every track.
    // (settings written by older versions may still say "Automix")
    #[serde(alias = "Automix")]
    Crossfade,
    /// In the settings it has a key of its own.
    #[serde(rename = "Crossfade", skip_deserializing)]
    Mix,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    pub mode: TransitionMode,
    /// Crossfade length in seconds.
    pub seconds: f32,
}

// ------------------------------------------------------------------- mix

/// Up to six points (place in the overlap 0‥1, value), with straight lines between them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Vec<(f32, f32)>", into = "Vec<(f32, f32)>")]
pub struct Curve {
    points: [(f32, f32); Self::MOST],
    count: u8,
}

impl Curve {
    pub const MOST: usize = 6;

    pub const fn flat(value: f32) -> Self {
        let mut points = [(0.0, 0.0); Self::MOST];
        points[0] = (0.0, value);
        Self { points, count: 1 }
    }

    /// The first six points; places are put in order, what is not a number becomes 0.
    pub fn new(points: &[(f32, f32)]) -> Self {
        // `total_cmp` sorts -0.0 before 0.0, and adding 0.0 makes them one
        let number = |x: f32| if x.is_finite() { x + 0.0 } else { 0.0 };
        let mut curve = Self { points: [(0.0, 0.0); Self::MOST], count: 0 };
        for (slot, &(place, value)) in curve.points.iter_mut().zip(points) {
            *slot = (number(place), number(value));
            curve.count += 1;
        }
        // stable: of two points at one place the later one stays later
        curve.points[..usize::from(curve.count)].sort_by(|a, b| a.0.total_cmp(&b.0));
        curve
    }

    pub fn points(&self) -> &[(f32, f32)] {
        &self.points[..usize::from(self.count)]
    }

    pub fn at(&self, place: f32) -> f32 {
        let points = self.points();
        let next = points.partition_point(|point| point.0 <= place);
        match (next.checked_sub(1).map(|i| points[i]), points.get(next)) {
            (Some((from, a)), Some(&(to, b))) => a + (b - a) * ((place - from) / (to - from)),
            (Some((_, value)), None) | (None, Some(&(_, value))) => value,
            (None, None) => 0.0,
        }
    }
}

impl From<Curve> for Vec<(f32, f32)> {
    fn from(curve: Curve) -> Self {
        curve.points().to_vec()
    }
}

impl TryFrom<Vec<(f32, f32)>> for Curve {
    type Error = &'static str;

    fn try_from(points: Vec<(f32, f32)>) -> Result<Self, Self::Error> {
        if !(1..=Self::MOST).contains(&points.len()) {
            return Err("a curve has one to six points");
        }
        if !points.iter().all(|(place, value)| (0.0..=1.0).contains(place) && value.is_finite()) {
            return Err("a point lies outside of the curve");
        }
        Ok(Self::new(&points))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Voice {
    /// Factor, 0‥2.
    pub volume: Curve,
    /// How much of what lies below 150 Hz is heard, 0‥1.
    pub bass: Curve,
    /// 0 is open. Above it a high-pass at `20 · 60^x` Hz, below it a low-pass at `17 500 · 50^x` Hz.
    pub filter: Curve,
}

impl Voice {
    pub const PLAIN: Self = Self { volume: Curve::flat(1.0), bass: Curve::flat(1.0), filter: Curve::flat(0.0) };
}

/// How fast a song runs: at `speed` for `hold` seconds, then evenly back to 1 over `glide` seconds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tempo {
    pub speed: f64,
    pub hold: f64,
    pub glide: f64,
}

impl Tempo {
    pub const SAME: Self = Self { speed: 1.0, hold: 0.0, glide: 0.0 };

    /// Speeds are kept between 0.5 and 2; what is not a number changes nothing.
    pub fn limited(self) -> Self {
        let speed = if self.speed.is_nan() { 1.0 } else { self.speed.clamp(0.5, 2.0) };
        // `max` takes the other one for what is not a number
        Self { speed, hold: self.hold.max(0.0), glide: self.glide.max(0.0) }
    }

    pub fn at(&self, heard: f64) -> f64 {
        let Self { speed, hold, glide } = self.limited();
        if heard <= hold {
            speed
        } else if heard < hold + glide {
            speed + (1.0 - speed) * (heard - hold) / glide
        } else {
            1.0
        }
    }

    /// Seconds of the song that have passed after `heard` seconds.
    pub fn passed(&self, heard: f64) -> f64 {
        let Self { speed, hold, glide } = self.limited();
        let held = speed * hold;
        let end = hold + glide;
        if heard <= hold {
            speed * heard
        } else if heard < end {
            held + (heard - hold) * (speed + self.at(heard)) / 2.0
        } else {
            held + glide * (speed + 1.0) / 2.0 + (heard - end)
        }
    }

    /// The other way round: the seconds that are heard until `passed` seconds of the song have passed.
    pub fn heard(&self, passed: f64) -> f64 {
        let Self { speed, hold, glide } = self.limited();
        let held = speed * hold;
        let glided = glide * (speed + 1.0) / 2.0;
        if passed <= held {
            passed / speed
        } else if passed < held + glided {
            let rest = passed - held;
            // the root in this form, as the usual one divides by zero at a speed of 1
            hold + 2.0 * rest / (speed + (speed * speed + 2.0 * (1.0 - speed) / glide * rest).sqrt())
        } else {
            hold + glide + (passed - (held + glided))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Blend,
    Rise,
    Drop,
    Echo,
    Crossfade,
    /// A crossfade on the beat.
    Fade,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Repeat {
    pub every: f64,
    pub level: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mix {
    pub kind: Kind,
    /// Second of the old song at which the new one begins to sound.
    pub leave: f64,
    /// Seconds both sound; 0 is a cut.
    pub length: f64,
    /// The place in the overlap, 0‥1, at which the new song takes over.
    pub takeover: f32,
    pub old: Voice,
    pub new: Voice,
    pub repeat: Option<Repeat>,
    /// Second of the new song with which it begins.
    pub enter: f64,
    pub tempo: Tempo,
}

impl Mix {
    /// Whether it lies in songs of these lengths.
    pub fn lies_in(&self, old_seconds: f64, new_seconds: f64) -> bool {
        // some lengths are only known in whole seconds
        let is_in = |song: f64, from: f64, lasts: f64| from < song && from + lasts <= song + 1.0;
        is_in(old_seconds, self.leave, self.length) && is_in(new_seconds, self.enter, self.tempo.passed(self.length))
    }
}

/// What the engine does at the end of the current song.
#[expect(clippy::large_enum_variant, reason = "Copy, because the output callback must not free it")]
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Follow {
    /// What the setting says; with `TransitionMode::Mix`, the crossfade.
    #[default]
    AsSet,
    Gapless,
    Mix(Mix),
}

// ------------------------------------------------------------------- plan

/// When and how to move from the current track to the next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    /// Position in the current track at which the next one starts.
    pub start_at: f64,
    /// Fade length in seconds; 0 = gapless cut when the track ends.
    pub fade: f32,
}

/// The gains of the outgoing and the incoming track `progress` (0‥1) into a crossfade: equal
/// power, so the sum sounds as loud throughout.
pub fn equal_power(progress: f32) -> (f32, f32) {
    let angle = progress.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    (angle.cos(), angle.sin())
}

pub fn plan(transition: Transition, cur_duration: f64) -> Plan {
    let gapless = Plan { start_at: cur_duration, fade: 0.0 };
    if cur_duration <= 0.0 {
        return gapless;
    }
    match transition.mode {
        TransitionMode::Off => gapless,
        TransitionMode::Crossfade | TransitionMode::Mix => {
            let fade = transition.seconds.min((cur_duration / 3.0) as f32).max(0.0);
            Plan { start_at: cur_duration - f64::from(fade), fade }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossfade_starts_before_the_end() {
        let t = Transition { mode: TransitionMode::Crossfade, seconds: 6.0 };
        let p = plan(t, 200.0);
        assert_eq!((p.start_at, p.fade), (194.0, 6.0));
        // short tracks never fade longer than a third of their length
        assert_eq!(plan(t, 9.0).fade, 3.0);
        let off = Transition { mode: TransitionMode::Off, seconds: 6.0 };
        assert_eq!(plan(off, 200.0).fade, 0.0);
    }

    #[test]
    fn crossfades_keep_the_power() {
        for p in [0.0, 0.25, 0.5, 0.9, 1.0] {
            let (out, inn) = equal_power(p);
            assert!((out * out + inn * inn - 1.0).abs() < 1e-5);
        }
        assert_eq!(equal_power(0.0), (1.0, 0.0));
        assert!(equal_power(1.0).0.abs() < 1e-6);
    }

    #[test]
    fn old_automix_setting_still_loads() {
        let mode: TransitionMode = serde_json::from_str("\"Automix\"").unwrap();
        assert_eq!(mode, TransitionMode::Crossfade);
    }

    #[test]
    fn mix_plays_as_a_crossfade_where_it_finds_nothing() {
        let as_set = |mode| plan(Transition { mode, seconds: 6.0 }, 200.0);
        assert_eq!(as_set(TransitionMode::Mix), as_set(TransitionMode::Crossfade));
    }

    #[test]
    fn a_curve_goes_straight_from_point_to_point() {
        let curve = Curve::new(&[(0.0, 1.0), (0.5, 1.0), (1.0, 0.0)]);
        assert_eq!([curve.at(-1.0), curve.at(0.25), curve.at(0.75), curve.at(2.0)], [1.0, 1.0, 0.5, 0.0]);
        assert_eq!(Curve::new(&[]).at(0.5), 0.0);
        assert!(Curve::new(&[(f32::NAN, 1.0), (0.5, f32::INFINITY)]).at(0.7).is_finite());
    }

    #[test]
    fn a_curve_takes_six_points_in_the_order_of_their_places() {
        let seven = [(0.6, 6.0), (0.1, 1.0), (0.2, 2.0), (0.3, 3.0), (0.4, 4.0), (0.5, 5.0), (0.7, 7.0)];
        let curve = Curve::new(&seven);
        assert_eq!([curve.at(0.1), curve.at(0.6), curve.at(0.7)], [1.0, 6.0, 6.0]);
        assert_eq!(Curve::new(&[(f32::NAN, 2.0), (1.0, f32::NAN)]), Curve::new(&[(0.0, 2.0), (1.0, 0.0)]));
    }

    #[test]
    fn two_points_at_one_place_are_a_jump() {
        let jump = Curve::new(&[(0.0, 0.0), (0.5, 0.0), (0.5, 1.0), (1.0, 1.0)]);
        assert_eq!([jump.at(0.499), jump.at(0.5), jump.at(0.501)], [0.0, 1.0, 1.0]);
        let at_the_start = Curve::new(&[(0.0, 1.0), (0.0, 0.0)]);
        assert_eq!([at_the_start.at(-0.1), at_the_start.at(0.0)], [1.0, 0.0]);
        let negative_zero = Curve::new(&[(0.0, 1.0), (-0.0, 0.0)]);
        assert_eq!([negative_zero.at(-0.1), negative_zero.at(0.0)], [1.0, 0.0]);
    }

    #[test]
    fn a_flat_curve_is_the_same_everywhere() {
        let flat = Curve::flat(0.7);
        assert_eq!([flat.at(-1.0), flat.at(0.0), flat.at(1.0)], [0.7; 3]);
        assert_eq!(flat, Curve::new(&[(0.0, 0.7)]));
    }

    #[test]
    fn a_tempo_goes_back_to_the_song_s_own() {
        let tempo = Tempo { speed: 1.08, hold: 10.0, glide: 20.0 };
        assert!((tempo.passed(10.0) - 10.8).abs() < 1e-9);
        assert!((tempo.passed(30.0) - (10.8 + 20.0 * 1.04)).abs() < 1e-9);
        assert!((tempo.passed(31.0) - tempo.passed(30.0) - 1.0).abs() < 1e-9);
        assert_eq!(Tempo::SAME.passed(7.5), 7.5);
        assert_eq!([tempo.at(0.0), tempo.at(10.0), tempo.at(30.0), tempo.at(40.0)], [1.08, 1.08, 1.0, 1.0]);
        assert!((tempo.at(20.0) - 1.04).abs() < 1e-9);
    }

    #[test]
    fn a_tempo_without_a_hold_or_a_glide_has_numbers() {
        for (hold, glide) in [(0.0, 0.0), (0.0, 8.0), (5.0, 0.0)] {
            let tempo = Tempo { speed: 0.92, hold, glide };
            for heard in [0.0, hold, hold + glide, 20.0] {
                assert!(tempo.at(heard).is_finite() && tempo.passed(heard).is_finite(), "{tempo:?} {heard}");
            }
            let seam = hold + glide;
            assert!((tempo.passed(seam) - (0.92 * hold + glide * 0.96)).abs() < 1e-12, "{tempo:?}");
        }
        assert_eq!(Tempo::SAME.at(0.0), 1.0);
    }

    #[test]
    fn a_place_in_a_song_is_heard_when_it_has_passed() {
        for speed in [0.5, 0.92, 0.999_999, 1.0, 1.000_001, 1.08, 2.0] {
            for (hold, glide) in [(0.0, 0.0), (0.0, 8.0), (5.0, 0.0), (15.9, 17.3), (1e9, 3.0), (2.0, 1e9), (f64::INFINITY, 0.0), (3.0, f64::INFINITY)] {
                let tempo = Tempo { speed, hold, glide };
                for heard in [0.0, 0.3, hold / 2.0, hold + glide / 3.0, hold + glide * 0.999, hold + glide + 40.0].into_iter().filter(|heard| heard.is_finite()) {
                    let back = tempo.heard(tempo.passed(heard));
                    assert!((back - heard).abs() <= 1e-9 * heard.max(1.0), "{tempo:?}: {back}, not {heard}");
                }
                for seam in [hold, hold + glide].into_iter().filter(|seam| seam.is_finite()) {
                    let place = tempo.passed(seam);
                    let [before, at, after] = [place - 1e-7, place, place + 1e-7].map(|place| tempo.heard(place));
                    assert!((at - seam).abs() <= 1e-12 * seam.max(1.0), "{tempo:?}: {at}, not {seam}");
                    assert!(before <= at && at <= after && after - before < 1e-6 * seam.max(1.0), "{tempo:?}: {before} {at} {after}");
                }
            }
        }
        for place in [0.0, 1.0 / 3.0, 7.1, 1e5] {
            assert_eq!(Tempo::SAME.heard(place).to_bits(), f64::to_bits(place), "songs without a mix are counted as before");
        }
    }

    #[test]
    fn an_odd_tempo_is_the_one_it_is_limited_to() {
        let (nan, endless) = (f64::NAN, f64::INFINITY);
        for (speed, limited) in [(9.0, 2.0), (0.01, 0.5), (-1.0, 0.5), (endless, 2.0), (nan, 1.0), (1.08, 1.08)] {
            let (odd, sensible) = (Tempo { speed, hold: 3.0, glide: 4.0 }, Tempo { speed: limited, hold: 3.0, glide: 4.0 });
            assert_eq!(odd.limited(), sensible);
            for x in [0.0, 2.0, 3.0, 5.0, 7.0, 9.0] {
                assert_eq!([odd.at(x), odd.passed(x), odd.heard(x)], [sensible.at(x), sensible.passed(x), sensible.heard(x)], "{speed} at {x}");
            }
        }
        for length in [nan, -5.0] {
            assert_eq!(Tempo { speed: 1.1, hold: length, glide: length }.limited(), Tempo { speed: 1.1, hold: 0.0, glide: 0.0 });
        }
    }

    #[test]
    fn a_mix_is_a_plain_value() {
        assert_eq!([Voice::PLAIN.volume, Voice::PLAIN.bass, Voice::PLAIN.filter], [Curve::flat(1.0), Curve::flat(1.0), Curve::flat(0.0)]);
        let kinds = [Kind::Blend, Kind::Rise, Kind::Drop, Kind::Echo, Kind::Crossfade, Kind::Fade];
        for kind in kinds {
            let mix = Mix {
                kind,
                leave: 180.0,
                length: 8.0,
                takeover: 0.5,
                old: Voice::PLAIN,
                new: Voice::PLAIN,
                repeat: Some(Repeat { every: 0.5, level: 0.6 }),
                enter: 4.0,
                tempo: Tempo::SAME,
            };
            let follow = Follow::Mix(mix);
            assert_ne!(follow, Follow::Gapless);
            assert_ne!(follow, Follow::Mix(Mix { enter: 5.0, ..mix }));
        }
        assert_eq!(Follow::default(), Follow::AsSet);
    }

    #[test]
    fn a_curve_shows_the_points_it_was_made_of() {
        let points = [(0.0, 1.0), (0.4, 0.25), (1.0, -0.5)];
        let (curve, flat) = (Curve::new(&points), Curve::flat(0.7));
        assert_eq!(curve.points(), points);
        assert_eq!(flat.points(), [(0.0, 0.7)]);
    }

    #[test]
    fn a_stored_curve_is_read_only_if_it_can_be_drawn() {
        let read = |text: &str| serde_json::from_str::<Curve>(text);
        assert_eq!(read("[[0, 1], [0.5, 0.25]]").unwrap(), Curve::new(&[(0.0, 1.0), (0.5, 0.25)]));
        let point = "[0.5, 1]";
        assert!(read(&format!("[{}]", [point; 6].join(","))).is_ok());
        assert!(read(&format!("[{}]", [point; 7].join(","))).is_err());
        for broken in ["[]", "[[0, \"x\"]]", "[[0, null]]", "[null]", "null", "[[0, 1e300]]", "[[-0.1, 1]]", "[[1.1, 1]]"] {
            assert!(read(broken).is_err(), "{broken}");
        }
        assert_eq!(serde_json::from_str::<Kind>("\"Fade\"").unwrap(), Kind::Fade);
    }
}
