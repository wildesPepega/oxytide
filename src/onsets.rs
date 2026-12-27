//! How strongly sounds begin in a song, and whether word times fit that. A port of the functions in
//! `scripts/word-lyrics-check.py`, whose numbers the tests hold it to.

/// A check passes from so many deviations of the best shift near 0 above the median of all shifts.
pub const GATE: f32 = 2.0;
/// The most gaps between neighbouring words that may be shorter than 100 ms, as a share of all.
pub const SHORT_GAPS: f32 = 0.07;

/// Half the width of the surroundings against which the flux is measured, in values: 3 s in all.
const AROUND: usize = 150;
/// So many shifts of 10 ms each are tried to both sides of 0.
const SHIFTS: usize = 150;
/// The shifts this far from 0 count as near: 50 ms.
const NEAR: usize = 5;

#[derive(Default)]
pub struct Collector {
    spectra: Option<Spectra>,
    is_spoilt: bool,
}

impl Collector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stereo samples as `audio::read_all` hands them on.
    pub fn push(&mut self, rate: u32, stereo: &[f32]) {
        // a packet without audio comes with the rate of the container
        if stereo.is_empty() || self.is_spoilt {
            return;
        }
        let is_usable = (8000..=192_000).contains(&rate) && self.spectra.as_ref().is_none_or(|spectra| spectra.rate == rate);
        if !is_usable {
            self.is_spoilt = true;
            self.spectra = None;
            return;
        }
        let spectra = self.spectra.get_or_insert_with(|| Spectra::new(rate));
        for &[left, right] in stereo.as_chunks::<2>().0 {
            let sample = 0.5 * left + 0.5 * right;
            spectra.push(if sample.is_finite() { sample } else { 0.0 });
        }
    }

    /// `None` if the rate changed on the way, lay outside 8000 to 192000 Hz, or nothing came.
    pub fn finish(self) -> Option<Curve> {
        let flux = self.spectra?.finish();
        Some(Curve(normalised(flux)))
    }
}

/// One spectrum every 10 ms, of which only what rose is kept.
struct Spectra {
    rate: u32,
    /// The last samples, one frame of them.
    ring: Vec<f32>,
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    /// The first bin of the band from 200 to 4000 Hz.
    low: usize,
    /// The band of the frame two back and of the last one.
    older: Vec<f32>,
    newer: Vec<f32>,
    /// The running mean of the band's mean magnitude.
    run: f64,
    samples: u64,
    frames: u64,
    /// The sample that completes the next frame.
    due: u64,
    flux: Vec<f32>,
}

impl Spectra {
    fn new(rate: u32) -> Self {
        // 46 ms at every rate, as the 1024 samples at 22050 Hz of the test
        let size = 1_usize << (1024.0 * f64::from(rate) / 22_050.0).log2().round() as u32;
        let low = (200 * size).div_ceil(rate as usize);
        let bins = 4000 * size / rate as usize + 1 - low;
        let window = (0..size).map(|k| (0.5 - 0.5 * (std::f64::consts::TAU * k as f64 / (size - 1) as f64).cos()) as f32);
        Self {
            rate,
            ring: vec![0.0; size],
            window: window.collect(),
            re: vec![0.0; size],
            im: vec![0.0; size],
            low,
            older: vec![0.0; bins],
            newer: vec![0.0; bins],
            run: 0.0,
            samples: 0,
            frames: 0,
            due: size as u64 / 2,
            flux: Vec::new(),
        }
    }

    fn push(&mut self, sample: f32) {
        let size = self.ring.len();
        self.ring[self.samples as usize & (size - 1)] = sample;
        self.samples += 1;
        if self.samples == self.due {
            self.frame();
            self.frames += 1;
            self.due = self.frames * u64::from(self.rate) / 100 + size as u64 / 2;
        }
    }

    fn frame(&mut self) {
        // the oldest sample is where the next one goes
        let oldest = self.samples as usize & (self.ring.len() - 1);
        let samples = self.ring[oldest..].iter().chain(&self.ring[..oldest]);
        for ((re, sample), window) in self.re.iter_mut().zip(samples).zip(&self.window) {
            *re = sample * window;
        }
        self.im.fill(0.0);
        crate::eq::fft(&mut self.re, &mut self.im);

        let bins = self.older.len();
        let magnitude = |(re, im): (&f32, &f32)| re.hypot(*im);
        let band = self.re[self.low..][..bins].iter().zip(&self.im[self.low..][..bins]).map(magnitude);
        let level = band.clone().map(f64::from).sum::<f64>() / bins as f64;
        self.run = level / 300.0 + self.run * 299.0 / 300.0;
        let scale = (5.0 / (self.run + 1e-6)) as f32;
        let mut rose = 0.0;
        for (older, magnitude) in self.older.iter_mut().zip(band) {
            let value = (magnitude * scale).ln_1p();
            rose += (value - *older).max(0.0);
            *older = value;
        }
        std::mem::swap(&mut self.older, &mut self.newer);
        // a flux belongs to the frame before the one that completes it, and the first one has none
        match self.frames {
            0 => self.flux.push(0.0),
            1 => {}
            _ => self.flux.push(rose),
        }
    }

    fn finish(mut self) -> Vec<f32> {
        let frames = (self.samples + self.ring.len() as u64 / 2) * 100 / u64::from(self.rate);
        while self.frames < frames {
            self.push(0.0);
        }
        if self.frames > 1 {
            self.flux.push(0.0);
        }
        self.flux
    }
}

/// The weighted sum of what `of` makes of the values around `at`, zeros beyond the ends.
fn around(weights: &[f64], values: &[f32], at: usize, of: impl Fn(f64) -> f64) -> f32 {
    let (from, to) = (at.saturating_sub(AROUND), (at + AROUND + 1).min(values.len()));
    let near = values[from..to].iter().zip(&weights[from + AROUND - at..]);
    near.map(|(&value, weight)| weight * of(f64::from(value))).sum::<f64>() as f32
}

fn median(values: &mut [f32]) -> f32 {
    let count = values.len();
    let (below, &mut upper, _) = values.select_nth_unstable_by(count / 2, f32::total_cmp);
    let lower = below.iter().copied().max_by(f32::total_cmp).filter(|_| count.is_multiple_of(2));
    lower.map_or(upper, |lower| f32::midpoint(lower, upper))
}

/// The flux against its surroundings. A song of 20 minutes may take 1 MB, which is room for two lists of its
/// values and no third.
fn normalised(mut flux: Vec<f32>) -> Vec<f32> {
    flux.shrink_to_fit();
    let mut weights: Vec<f64> = (0..=2 * AROUND).map(|k| 0.5 - 0.5 * (std::f64::consts::PI * k as f64 / AROUND as f64).cos()).collect();
    let sum: f64 = weights.iter().sum();
    weights.iter_mut().for_each(|weight| *weight /= sum);

    let mut other: Vec<f32> = (0..flux.len()).map(|i| around(&weights, &flux, i, |v| v)).collect();
    flux.iter_mut().zip(&other).for_each(|(value, mean)| *value -= mean);
    let deviations = |other: &mut [f32], rest: &[f32]| {
        for (i, deviation) in other.iter_mut().enumerate() {
            *deviation = around(&weights, rest, i, |v| v * v).max(1e-6).sqrt();
        }
    };
    deviations(&mut other, &flux);
    // the median reorders them, so they are worked out once more
    let floor = 0.3 * median(&mut other);
    deviations(&mut other, &flux);
    flux.iter_mut().zip(&other).for_each(|(value, deviation)| *value = (*value / (deviation + floor)).clamp(-1.0, 4.0));
    flux
}

/// The onset strength of a song, one value per 10 ms.
pub struct Curve(Vec<f32>);

impl Curve {
    #[cfg(test)]
    pub fn values(&self) -> &[f32] {
        &self.0
    }

    /// A sound begins at each of these times, and nowhere else.
    #[cfg(test)]
    pub fn with_beginnings(starts: &[f64], seconds: f64) -> Self {
        let mut values = vec![0.0; (seconds * 100.0) as usize];
        starts.iter().for_each(|start| values[(start * 100.0).round() as usize] = 4.0);
        Self(values)
    }

    /// How far the best shift near 0 stands above the others; `starts` in seconds.
    pub fn gate(&self, starts: &[f64]) -> f32 {
        if starts.is_empty() {
            return 0.0;
        }
        let means: Vec<f64> = (0..=2 * SHIFTS)
            .map(|k| {
                let shift = k as f64 - SHIFTS as f64;
                starts.iter().map(|start| self.at(start * 100.0 + shift)).sum::<f64>() / starts.len() as f64
            })
            .collect();
        let mean_at = |k: usize| means.get(k).copied().unwrap_or(0.0);
        let smooth: Vec<f64> = (0..means.len()).map(|k| 0.25 * mean_at(k.wrapping_sub(1)) + 0.5 * mean_at(k) + 0.25 * mean_at(k + 1)).collect();

        let count = smooth.len() as f64;
        let mean = smooth.iter().sum::<f64>() / count;
        let deviation = (smooth.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / count).sqrt();
        if deviation == 0.0 {
            return 0.0;
        }
        let best = smooth[SHIFTS - NEAR..=SHIFTS + NEAR].iter().copied().fold(f64::MIN, f64::max);
        let mut sorted = smooth;
        sorted.sort_by(f64::total_cmp);
        ((best - sorted[SHIFTS]) / deviation) as f32
    }

    /// The curve at a place counted in values, linear between two of them and 0 outside.
    fn at(&self, place: f64) -> f64 {
        let Some(last) = self.0.len().checked_sub(1) else { return 0.0 };
        if !(0.0..=last as f64).contains(&place) {
            return 0.0;
        }
        let before = place as usize;
        let (low, high) = (f64::from(self.0[before]), f64::from(self.0[(before + 1).min(last)]));
        low + (high - low) * (place - before as f64)
    }
}

/// Whether word times may be shown: `short_gaps` is the share of gaps between neighbouring words under 100 ms.
pub fn accepts(curve: &Curve, starts: &[f64], short_gaps: f32) -> bool {
    let gate = curve.gate(starts);
    gate.is_finite() && gate >= GATE && short_gaps <= SHORT_GAPS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dice, the song and the words of `scripts/word-lyrics-check.py`, in the same order of additions.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 11) as f64 / (1_u64 << 53) as f64
        }
    }

    fn lyric() -> Vec<Vec<usize>> {
        let (mut dice, mut lines, mut t) = (Dice(7), Vec::new(), 5000);
        for _ in 0..14 {
            let mut words = Vec::new();
            for _ in 0..6 {
                words.push(t);
                t += 180 + (dice.roll() * 420.0) as usize;
            }
            lines.push(words);
            t += 900 + (dice.roll() * 1600.0) as usize;
        }
        lines
    }

    fn song(rate: usize) -> Vec<f32> {
        let seconds = 70;
        let mut env = vec![0.02; rate * seconds];
        let mut burst = |start: usize, amp: f64, length: usize| {
            for (i, value) in env.iter_mut().skip(start).take(length).enumerate() {
                *value += amp * (1.0 - i as f64 / length as f64);
            }
        };
        for k in 0..seconds * 2 {
            burst(k * rate / 2, 0.25, rate / 20);
        }
        for t in lyric().into_iter().flatten() {
            burst(t * rate / 1000, 0.6, rate / 10);
        }
        let mut dice = Dice(3);
        env.into_iter().map(|env| ((2.0 * dice.roll() - 1.0) * env) as f32).collect()
    }

    /// The word starts in seconds, up to 20 ms beside the sound and then moved.
    fn heard(moved: i64) -> Vec<f64> {
        let mut dice = Dice(11);
        let words = lyric().into_iter().flatten();
        words.map(|t| (t as i64 + (dice.roll() * 41.0) as i64 - 20 + moved) as f64 / 1000.0).collect()
    }

    fn stereo(mono: &[f32]) -> Vec<f32> {
        mono.iter().flat_map(|&sample| [sample, sample]).collect()
    }

    /// The curve of a song that comes in packets of so many frames.
    fn curve_of(rate: u32, stereo: &[f32], packet: usize) -> Option<Curve> {
        let mut collector = Collector::new();
        stereo.chunks(packet * 2).for_each(|packet| collector.push(rate, packet));
        collector.finish()
    }

    #[test]
    fn the_made_up_song_is_that_of_the_script() {
        for (rate, first, squares) in [
            (22_050, [-0.208_866_491_913_795_47, -0.094_515_122_473_239_9, 0.126_380_261_394_586_1], 10_141.072_531),
            (44_100, [-0.208_866_491_913_795_47, -0.094_554_878_771_305_08, 0.126_486_718_654_632_57], 20_330.923_448),
        ] {
            let x = song(rate);
            assert_eq!(x.len(), rate * 70);
            for (is, wanted) in x.iter().zip(first) {
                assert!((f64::from(*is) - wanted).abs() < 1e-7, "{is} and not {wanted}");
            }
            let sum: f64 = x.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
            assert!((sum - squares).abs() < 0.01, "{sum} and not {squares}");
        }
        let words = heard(0);
        assert_eq!(words[..6], [5.015, 5.391, 5.951, 6.516, 6.839, 7.129]);
        assert_eq!((words.last(), words.len()), (Some(&60.479), 84));
    }

    /// What the script prints for one rate: five values of the curve, its mean, and per move of the words the
    /// gate and the answer.
    struct Frozen {
        rate: u32,
        values: [f32; 5],
        mean: f64,
        words: [(i64, f32, bool); 5],
    }

    const FROZEN: [Frozen; 2] = [
        Frozen {
            rate: 22_050,
            values: [1.6702, -0.2654, 1.2533, 1.019, 0.1389],
            mean: 0.00074,
            words: [(0, 8.5654, true), (300, 0.3479, false), (-30, 8.5503, true), (80, -0.2905, false), (-80, 5.0687, true)],
        },
        Frozen {
            rate: 44_100,
            values: [1.5486, -0.1188, 1.5318, 0.9509, -0.0268],
            mean: 0.00092,
            words: [(0, 8.5557, true), (300, 0.3024, false), (-30, 8.5384, true), (80, -0.2959, false), (-80, 5.0281, true)],
        },
    ];

    fn made_up_curve(rate: u32, packet: usize) -> Curve {
        curve_of(rate, &stereo(&song(rate as usize)), packet).expect("a curve")
    }

    #[test]
    fn the_curve_is_that_of_the_script() {
        for frozen in FROZEN {
            let rate = frozen.rate;
            let curve = made_up_curve(rate, 1024);
            assert_eq!(curve.0.len(), 7002, "at {rate} Hz");
            let values = [500, 1234, 3000, 5000, 6999].map(|at| curve.0[at]);
            assert!(values.iter().zip(frozen.values).all(|(is, wanted)| (is - wanted).abs() < 0.01), "at {rate} Hz: {values:?}");
            let mean = curve.0.iter().map(|&v| f64::from(v)).sum::<f64>() / curve.0.len() as f64;
            assert!((mean - frozen.mean).abs() < 0.001, "at {rate} Hz: mean {mean}");
            println!("rate {rate}: values {values:?} mean {mean:.5}");
        }
    }

    #[test]
    fn the_gates_are_those_of_the_script() {
        for frozen in FROZEN {
            let rate = frozen.rate;
            let curve = made_up_curve(rate, 1024);
            for (moved, wanted, is_accepted) in frozen.words {
                let gate = curve.gate(&heard(moved));
                println!("rate {rate}, moved by {moved} ms: gate {gate:.4}, frozen {wanted:.4}");
                assert!((gate - wanted).abs() < 0.02, "at {rate} Hz, moved by {moved} ms: {gate} and not {wanted}");
                assert_eq!(accepts(&curve, &heard(moved), 0.0), is_accepted, "at {rate} Hz, moved by {moved} ms");
            }
        }
    }

    #[test]
    fn packets_of_any_size_give_the_same_curve() {
        let x = stereo(&song(22_050));
        let whole = curve_of(22_050, &x, x.len()).expect("a curve").0;
        for packet in [1, 577, 4096] {
            assert!(curve_of(22_050, &x, packet).expect("a curve").0 == whole, "in packets of {packet}");
        }
    }

    #[test]
    fn packets_without_audio_say_nothing_about_the_rate() {
        let x = stereo(&song(22_050));
        let mut collector = Collector::new();
        collector.push(48_000, &[]);
        for packet in x.chunks(2048) {
            collector.push(22_050, packet);
            collector.push(48_000, &[]);
        }
        assert!(collector.finish().is_some_and(|curve| curve.0.len() == 7002));
    }

    #[test]
    fn a_song_that_has_nothing_to_hear_is_refused() {
        let silence = vec![0.0; 22_050 * 10 * 2];
        for (what, x) in [("silence", silence.as_slice()), ("one sample", &[0.5, 0.5]), ("less than a frame", &[0.5; 600])] {
            let curve = curve_of(22_050, x, 1024).expect(what);
            assert!(curve.0.iter().all(|v| v.is_finite()), "{what}: {:?}", curve.0);
            for starts in [&[0.0, 0.005, 1.0][..], &[]] {
                assert!(curve.gate(starts).is_finite(), "{what}");
                assert!(!accepts(&curve, starts, 0.0), "{what}");
            }
        }
    }

    #[test]
    fn samples_that_are_no_numbers_count_as_silence() {
        let mut x = stereo(&song(22_050));
        let mut broken = x.clone();
        for (i, bad) in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY].into_iter().enumerate() {
            x[i * 100_000 + 2] = 0.0;
            x[i * 100_000 + 3] = 0.0;
            broken[i * 100_000 + 2] = bad;
            broken[i * 100_000 + 3] = bad;
        }
        assert!(curve_of(22_050, &broken, 1024).expect("a curve").0 == curve_of(22_050, &x, 1024).expect("a curve").0);
    }

    #[test]
    fn a_rate_that_is_no_use_gives_no_curve() {
        let x = [0.5; 2048];
        let mut changed = Collector::new();
        changed.push(22_050, &x);
        changed.push(44_100, &x);
        changed.push(22_050, &x);
        assert!(changed.finish().is_none());
        for rate in [0, 4000, 7999, 192_001, 400_000] {
            assert!(curve_of(rate, &x, 1024).is_none(), "{rate} Hz");
        }
        for rate in [8000, 192_000] {
            assert!(curve_of(rate, &x, 1024).is_some(), "{rate} Hz");
        }
        assert!(Collector::new().finish().is_none());
    }

    #[test]
    fn the_short_gaps_and_the_gate_both_have_to_pass() {
        let curve = made_up_curve(22_050, 1024);
        assert!(accepts(&curve, &heard(0), 0.07));
        assert!(!accepts(&curve, &heard(0), 0.0701));
        assert!(!accepts(&curve, &heard(0), f32::NAN));
        let broken = Curve(vec![f32::NAN; 7002]);
        assert!(broken.gate(&heard(0)).is_nan());
        assert!(!accepts(&broken, &heard(0), 0.0));
    }
}
