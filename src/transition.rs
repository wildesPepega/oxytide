//! Transitions between tracks: gapless playback, a fixed-length crossfade, or a mix made for the two songs.

mod mix;

#[expect(unused_imports, reason = "the app asks for the transition between its songs")]
pub use mix::{key_of, mix, sung, Side};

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
#[cfg_attr(not(test), expect(dead_code, reason = "the mixer follows it"))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Curve {
    points: [(f32, f32); 6],
    count: u8,
}

#[cfg_attr(not(test), expect(dead_code, reason = "the mixer follows it"))]
impl Curve {
    pub const fn flat(value: f32) -> Self {
        let mut points = [(0.0, 0.0); 6];
        points[0] = (0.0, value);
        Self { points, count: 1 }
    }

    /// The first six points; places are put in order, what is not a number becomes 0.
    pub fn new(points: &[(f32, f32)]) -> Self {
        // `total_cmp` sorts -0.0 before 0.0, and adding 0.0 makes them one
        let number = |x: f32| if x.is_finite() { x + 0.0 } else { 0.0 };
        let mut curve = Self { points: [(0.0, 0.0); 6], count: 0 };
        for (slot, &(place, value)) in curve.points.iter_mut().zip(points) {
            *slot = (number(place), number(value));
            curve.count += 1;
        }
        // stable: of two points at one place the later one stays later
        curve.points[..usize::from(curve.count)].sort_by(|a, b| a.0.total_cmp(&b.0));
        curve
    }

    pub fn at(&self, place: f32) -> f32 {
        let points = &self.points[..usize::from(self.count)];
        let next = points.partition_point(|point| point.0 <= place);
        match (next.checked_sub(1).map(|i| points[i]), points.get(next)) {
            (Some((from, a)), Some(&(to, b))) => a + (b - a) * ((place - from) / (to - from)),
            (Some((_, value)), None) | (None, Some(&(_, value))) => value,
            (None, None) => 0.0,
        }
    }
}

#[cfg_attr(not(test), expect(dead_code, reason = "the mixer follows it"))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Voice {
    /// Factor, 0‥2.
    pub volume: Curve,
    /// How much of what lies below 150 Hz is heard, 0‥1.
    pub bass: Curve,
    /// 0 is open. Above it a high-pass at `20 · 60^x` Hz, below it a low-pass at `17 500 · 50^x` Hz.
    pub filter: Curve,
}

#[cfg_attr(not(test), expect(dead_code, reason = "the mixer follows it"))]
impl Voice {
    pub const PLAIN: Self = Self { volume: Curve::flat(1.0), bass: Curve::flat(1.0), filter: Curve::flat(0.0) };
}

/// How fast a song runs: at `speed` for `hold` seconds, then evenly back to 1 over `glide` seconds.
#[cfg_attr(not(test), expect(dead_code, reason = "the decoder thread stretches by it"))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tempo {
    pub speed: f64,
    pub hold: f64,
    pub glide: f64,
}

#[cfg_attr(not(test), expect(dead_code, reason = "the decoder thread stretches by it"))]
impl Tempo {
    pub const SAME: Self = Self { speed: 1.0, hold: 0.0, glide: 0.0 };

    pub fn at(&self, heard: f64) -> f64 {
        if heard <= self.hold {
            self.speed
        } else if heard < self.hold + self.glide {
            self.speed + (1.0 - self.speed) * (heard - self.hold) / self.glide
        } else {
            1.0
        }
    }

    /// Seconds of the song that have passed after `heard` seconds.
    pub fn passed(&self, heard: f64) -> f64 {
        let held = self.speed * self.hold;
        let end = self.hold + self.glide;
        if heard <= self.hold {
            self.speed * heard
        } else if heard < end {
            let gliding = heard - self.hold;
            held + gliding * (self.speed + self.at(heard)) / 2.0
        } else {
            held + self.glide * (self.speed + 1.0) / 2.0 + (heard - end)
        }
    }
}

#[cfg_attr(not(test), expect(dead_code, reason = "the app chooses it"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Blend,
    Rise,
    Drop,
    Echo,
    Crossfade,
}

#[cfg_attr(not(test), expect(dead_code, reason = "the mixer plays it"))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Repeat {
    pub every: f64,
    pub level: f32,
}

#[cfg_attr(not(test), expect(dead_code, reason = "the engine plays it"))]
#[derive(Clone, Copy, Debug, PartialEq)]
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

/// What the engine does at the end of the current song.
#[cfg_attr(not(test), expect(dead_code, reason = "the app sends it with the next song"))]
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
    fn mix_loads_and_plays_as_a_crossfade() {
        let mode: TransitionMode = serde_json::from_str("\"Mix\"").unwrap();
        assert_eq!(mode, TransitionMode::Mix);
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
    fn a_mix_is_a_plain_value() {
        assert_eq!([Voice::PLAIN.volume, Voice::PLAIN.bass, Voice::PLAIN.filter], [Curve::flat(1.0), Curve::flat(1.0), Curve::flat(0.0)]);
        let kinds = [Kind::Blend, Kind::Rise, Kind::Drop, Kind::Echo, Kind::Crossfade];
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
}
