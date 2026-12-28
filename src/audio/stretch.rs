use std::f64::consts::PI;

use crate::transition::Tempo;

/// Seconds from one piece of the song to the next; a piece fades in over one step and out over the next.
const STEP: f64 = 0.023;
/// Seconds a piece may lie beside its place, to fit the one before it.
const REACH: f64 = 0.012;
/// Seconds between two places of the first, rough search, and between two samples that are compared: 8 and 4 frames
/// at 44.1 kHz.
const ROUGH: f64 = 8.0 / 44_100.0;
const APART: f64 = 4.0 / 44_100.0;
/// Seconds at the end of the glide over which `REACH` shrinks to nothing: the untouched song comes in at its exact
/// place, and a jump there would leave a hole in a held note.
const NARROWING: f64 = 2.0;

/// Changes the tempo of interleaved stereo and keeps the pitch.
pub struct Stretch {
    tempo: Tempo,
    rate: f64,
    /// These four in frames, `narrowing` in steps.
    step: usize,
    reach: usize,
    rough: usize,
    apart: usize,
    narrowing: usize,
    /// What is still needed of the song, from frame `base` on.
    buffer: Vec<f32>,
    base: usize,
    /// Steps handed on.
    steps: usize,
    /// The frame of the song that would follow without a change of tempo.
    next: usize,
    /// The step in which the untouched song fades in, and how many frames it is ahead of what was heard by then.
    last: usize,
    ahead: isize,
    is_untouched: bool,
}

impl Stretch {
    /// Speeds are kept between 0.5 and 2.
    pub fn new(rate: u32, tempo: Tempo) -> Self {
        let speed = if tempo.speed.is_nan() { 1.0 } else { tempo.speed.clamp(0.5, 2.0) };
        // `max` takes the other one for what is not a number
        let tempo = Tempo { speed, hold: tempo.hold.max(0.0), glide: tempo.glide.max(0.0) };
        let rate = f64::from(rate.max(1));
        let frames = |seconds: f64| (seconds * rate).round() as usize;
        let step = frames(STEP).max(1);
        let end = tempo.hold + tempo.glide;
        Self {
            tempo,
            rate,
            step,
            reach: frames(REACH),
            rough: frames(ROUGH).max(1),
            apart: frames(APART).max(1),
            narrowing: frames(tempo.glide.min(NARROWING)) / step,
            buffer: Vec::new(),
            base: 0,
            steps: 0,
            next: 0,
            last: ((end * rate).ceil() as usize / step).saturating_sub(1).max(1),
            ahead: ((tempo.passed(end) - end) * rate).round() as isize,
            is_untouched: speed == 1.0 || end == 0.0,
        }
    }

    /// Hands on what is ready. Once the tempo is the song's own again, samples pass unchanged.
    pub fn push(&mut self, stereo: &[f32], out: &mut Vec<f32>) {
        // in small pieces, so that the buffer stays small
        for piece in stereo.chunks(self.step * 2) {
            if self.is_untouched {
                out.extend_from_slice(piece);
            } else {
                self.buffer.extend_from_slice(piece);
                while self.advance(out) {}
            }
        }
    }

    /// The rest of the song follows as it is: no other place would fit as well, and it ends less than a step off.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        if !self.is_untouched {
            self.pass_on(out);
        }
    }

    fn end(&self) -> usize {
        self.base + self.buffer.len() / 2
    }

    /// Hands on one step if everything it could need is there.
    fn advance(&mut self, out: &mut Vec<f32>) -> bool {
        if self.is_untouched {
            return false;
        }
        let is_last = self.steps == self.last;
        let (want, reach) = if self.steps == 0 {
            (0, 0)
        } else if is_last {
            ((self.steps * self.step).saturating_add_signed(self.ahead), 0)
        } else {
            // the middle of the piece is where the tempo puts it
            let middle = ((self.steps + 1) * self.step) as f64 / self.rate;
            let reach = match self.narrowing {
                0 => self.reach,
                steps => {
                    let left = steps.min(self.last - self.steps) as f64 / steps as f64;
                    // flatter at its end, where the steps of an even one are a third of a wave at 2.5 kHz
                    (self.reach as f64 * left.powf(1.5)).round() as usize
                }
            };
            (((self.tempo.passed(middle) * self.rate).round() as usize).saturating_sub(self.step), reach)
        };
        let want = want.max(self.base);
        if self.end() < self.next.max(want + reach) + self.step {
            return false;
        }
        let first = want.saturating_sub(reach).max(self.base);
        let is_near = want.abs_diff(self.next) <= 1;
        let at = if reach == 0 {
            want
        } else if is_near {
            self.next
        } else {
            self.search(first, want, reach)
        };
        self.fade(at, out);
        self.steps += 1;
        if is_last {
            self.pass_on(out);
            return false;
        }
        let unneeded = self.next.min(first) - self.base;
        self.buffer.drain(..unneeded * 2);
        self.base += unneeded;
        true
    }

    fn frames(&self, from: usize, count: usize) -> &[[f32; 2]] {
        self.buffer[(from - self.base) * 2..][..count * 2].as_chunks().0
    }

    /// From what would follow to the song from `at` on.
    fn fade(&mut self, at: usize, out: &mut Vec<f32>) {
        for (i, (old, new)) in self.frames(self.next, self.step).iter().zip(self.frames(at, self.step)).enumerate() {
            let share = (0.5 - 0.5 * (PI * i as f64 / self.step as f64).cos()) as f32;
            // of two equal samples this is that sample
            out.extend([0, 1].map(|side| old[side] + (new[side] - old[side]) * share));
        }
        self.next = at + self.step;
    }

    /// The rest of the buffer; what comes after it needs none.
    fn pass_on(&mut self, out: &mut Vec<f32>) {
        out.extend_from_slice(&self.buffer[(self.next - self.base) * 2..]);
        self.buffer = Vec::new();
        self.is_untouched = true;
    }

    /// The place from `first` to as far behind `want` where the song is most like what would follow; the nearest to
    /// `want` if there are several, as in silence.
    fn search(&self, first: usize, want: usize, reach: usize) -> usize {
        let middle = want - first;
        let most = middle + reach;
        let wanted = self.frames(self.next, self.step);
        let song = self.frames(first, most + self.step);
        // both sides and not their sum, in which a sound in opposite phase is missing
        let likeness = |at: usize| {
            let (mut both, mut power) = (0.0f64, 1e-9f64);
            for (a, b) in wanted.iter().zip(&song[at..]).step_by(self.apart) {
                let ([al, ar], [bl, br]) = (a.map(f64::from), b.map(f64::from));
                both += al * bl + ar * br;
                power += bl * bl + br * br;
            }
            both / power.sqrt()
        };
        let best = |places: &mut dyn Iterator<Item = usize>| {
            let by_likeness = |a: &(f64, usize), b: &(f64, usize)| a.0.total_cmp(&b.0).then(b.1.abs_diff(middle).cmp(&a.1.abs_diff(middle)));
            places.map(|at| (likeness(at), at)).max_by(by_likeness).map_or(middle, |(_, at)| at)
        };
        let rough = best(&mut (middle % self.rough..=most).step_by(self.rough));
        first + best(&mut (rough.saturating_sub(self.rough)..=(rough + self.rough).min(most)))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::f64::consts::TAU;

    const RATE: u32 = 44_100;

    /// The second at which this place of the song is heard.
    fn heard(tempo: Tempo, place: f64) -> f64 {
        let (mut from, mut to) = (0.0, 2.0 * place + 1.0);
        for _ in 0..80 {
            let middle = f64::midpoint(from, to);
            if tempo.passed(middle) < place { from = middle } else { to = middle }
        }
        from
    }

    fn step(rate: u32) -> usize {
        (f64::from(rate) * 0.023).round() as usize
    }

    fn stretched(rate: u32, tempo: Tempo, source: &[f32], piece: usize) -> Vec<f32> {
        let mut stretch = Stretch::new(rate, tempo);
        let mut out = Vec::new();
        for piece in source.chunks(piece) {
            stretch.push(piece, &mut out);
        }
        stretch.finish(&mut out);
        out
    }

    /// The same sound left and, half as loud, right.
    fn stereo(rate: u32, seconds: f64, sample: impl Fn(f64) -> f64) -> Vec<f32> {
        let frames = (seconds * f64::from(rate)) as usize;
        (0..frames).map(|frame| sample(frame as f64 / f64::from(rate)) as f32).flat_map(|value| [value, value / 2.0]).collect()
    }

    pub fn noise(frames: usize) -> Vec<f32> {
        let mut state = 0x2545_f491_u32;
        std::iter::repeat_with(|| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (f64::from(state) / f64::from(u32::MAX) - 0.5) as f32
        })
        .take(frames * 2)
        .collect()
    }

    fn left(stereo: &[f32]) -> Vec<f64> {
        stereo.iter().step_by(2).map(|&sample| f64::from(sample)).collect()
    }

    fn level(samples: &[f64]) -> f64 {
        10.0 * (samples.iter().map(|s| s * s).sum::<f64>() / samples.len() as f64).log10()
    }

    #[test]
    fn a_tone_keeps_its_pitch_and_its_level() {
        let source = stereo(RATE, 10.0, |t| (t * 1000.0 * TAU).sin() * 0.5);
        for speed in [0.93, 1.08] {
            let tempo = Tempo { speed, hold: 60.0, glide: 16.0 };
            let out = stretched(RATE, tempo, &source, 2304);
            let expected = 10.0 / speed * f64::from(RATE);
            assert!((out.len() as f64 / 2.0 - expected).abs() <= step(RATE) as f64, "{speed}: {} of {expected}", out.len() / 2);

            let tone = left(&out);
            let rises: Vec<f64> = tone.windows(2).enumerate().filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0).map(|(i, w)| i as f64 - w[0] / (w[1] - w[0])).collect();
            let hz = (rises.len() - 1) as f64 / (rises[rises.len() - 1] - rises[0]) * f64::from(RATE);
            assert!((hz - 1000.0).abs() <= 2.0, "{speed}: {hz} Hz");
            let own = level(&left(&source));
            for (i, part) in tone.as_chunks::<441>().0.iter().enumerate() {
                assert!((level(part) - own).abs() <= 0.5, "{speed}: {} dB off after {i} x 10 ms", level(part) - own);
            }
        }
    }

    /// The level of the quietest window of so many seconds.
    fn quietest(samples: &[f64], window: f64) -> f64 {
        samples.windows((window * f64::from(RATE)).round() as usize).step_by(44).map(level).fold(f64::MAX, f64::min)
    }

    /// Notes that are held, in Hz, and the seconds over which their level is even.
    const HELD: [(&[f64], f64); 6] = [
        (&[440.0], 0.005),
        (&[1000.0], 0.005),
        (&[2500.0], 0.005),
        (&[4000.0], 0.005),
        (&[110.0, 220.0, 330.0, 440.0], 1.0 / 110.0),
        (&[55.0], 1.0 / 55.0),
    ];

    fn held(hz: &[f64], seconds: f64, phase: f64) -> Vec<f32> {
        stereo(RATE, seconds, |t| hz.iter().map(|hz| ((t * hz + phase) * TAU).sin() * 0.2).sum())
    }

    #[test]
    fn a_held_note_has_no_hole_where_the_glide_ends() {
        for (hz, window) in HELD {
            for (i, speed) in [1.08, 0.92, 1.06, 0.95, 1.04, 0.97, 1.02, 0.985].into_iter().enumerate() {
                for glide in [8.0, 16.0] {
                    let tempo = Tempo { speed, hold: 0.31 + 0.017 * i as f64, glide };
                    let source = held(hz, glide + 2.0, 0.13 * i as f64);
                    let out = left(&stretched(RATE, tempo, &source, 2304));
                    let seam = ((tempo.hold + glide) * f64::from(RATE)) as usize;
                    let lost = quietest(&left(&source), window) - quietest(&out[seam - 110_250..seam + 4410], window);
                    assert!(lost <= 2.0, "{hz:?} Hz, {tempo:?}: {lost:.1} dB");
                }
            }
        }
    }

    #[test]
    fn a_held_note_has_no_hole_before_the_song_ends() {
        for (hz, window) in HELD {
            for (i, speed) in [1.08, 0.92, 1.05, 0.96].into_iter().enumerate() {
                for more in 0..12 {
                    let source = held(hz, 1.0 + 0.0037 * f64::from(more), 0.13 * i as f64);
                    let out = left(&stretched(RATE, Tempo { speed, hold: 60.0, glide: 16.0 }, &source, 2304));
                    let lost = quietest(&left(&source), window) - quietest(&out, window);
                    assert!(lost <= 2.0, "{hz:?} Hz at {speed}, {more}: {lost:.1} dB");
                }
            }
        }
    }

    #[test]
    fn what_is_only_in_the_difference_of_the_sides_keeps_its_level() {
        let frames = RATE as usize * 4;
        for speed in [1.08, 0.93, 1.03] {
            for hz in [440.0, 1000.0] {
                let mut source = noise(frames);
                for (frame, sides) in source.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    let t = frame as f64 / f64::from(RATE);
                    let middle = sides[0] * (-(t % 0.25) * 20.0).exp() as f32;
                    let tone = ((t * hz * TAU).sin() * 0.2) as f32;
                    *sides = [middle + tone, middle - tone];
                }
                let difference = |stereo: &[f32]| -> Vec<f64> { stereo.as_chunks::<2>().0.iter().map(|[l, r]| f64::from(l - r)).collect() };
                let out = stretched(RATE, Tempo { speed, hold: 60.0, glide: 0.0 }, &source, 2304);
                let lost = quietest(&difference(&source), 0.005) - quietest(&difference(&out), 0.005);
                assert!(lost <= 1.0, "{hz} Hz at {speed}: {lost:.1} dB");
            }
        }
    }

    #[test]
    fn clicks_are_heard_where_the_tempo_puts_them() {
        const LENGTH: f64 = 0.003;
        let source = stereo(RATE, 66.0, |t| {
            let since = t % 0.5;
            if since < LENGTH { (since * 2000.0 * TAU).cos() * (1.0 - since / LENGTH) } else { 0.0 }
        });
        for speed in [1.05, 0.93, 1.08] {
            let tempo = Tempo { speed, hold: 8.0, glide: 16.0 };
            let out = left(&stretched(RATE, tempo, &source, 2304));
            let second = |frame: usize| frame as f64 / f64::from(RATE);
            let expected: Vec<f64> = (0..132).map(|click| heard(tempo, f64::from(click) * 0.5)).collect();
            assert!(expected[131] > 60.0);
            for (click, &at) in expected.iter().enumerate() {
                let from = ((at - 0.1).max(0.0) * f64::from(RATE)) as usize;
                let near = &out[from..(from + 8820).min(out.len())];
                let found = near.iter().position(|s| s.abs() > 0.5).unwrap_or_else(|| panic!("{speed}: no click {click}"));
                assert!((second(from + found) - at).abs() <= 0.012, "{speed}: click {click} at {} instead of {at}", second(from + found));
            }
            for (frame, sample) in out.iter().enumerate().filter(|(_, s)| s.abs() > 0.01) {
                let at = second(frame);
                assert!(expected.iter().any(|&click| (click - 0.012..=click + 0.012 + LENGTH).contains(&at)), "{speed}: {sample} at {at}");
            }
        }
    }

    #[test]
    fn after_the_glide_the_samples_are_those_of_the_song() {
        for rate in [22_050, RATE, 96_000] {
            let source = noise(rate as usize * 5);
            for (speed, hold, glide) in [(1.08, 1.0, 2.0), (0.93, 1.0, 2.0), (1.05, 0.0, 1.7), (0.95, 1.3, 0.0)] {
                let tempo = Tempo { speed, hold, glide };
                let out = stretched(rate, tempo, &source, 2304);
                let own = ((hold + glide) * f64::from(rate)).ceil() as usize;
                let place = (tempo.passed(own as f64 / f64::from(rate)) * f64::from(rate)).round() as usize;
                assert!(out[own * 2..] == source[place * 2..], "{tempo:?} at {rate} Hz");
                assert_ne!(out[..own * 2], source[..own * 2]);
            }
        }
    }

    #[test]
    fn the_size_of_the_pieces_does_not_matter() {
        let source = noise(150_001);
        for (hold, glide) in [(0.8, 1.0), (60.0, 0.0)] {
            let tempo = Tempo { speed: 1.07, hold, glide };
            let whole = stretched(RATE, tempo, &source, source.len());
            assert_ne!(whole, source);
            for piece in [1, 7, 1152, 65_536] {
                assert!(stretched(RATE, tempo, &source, piece) == whole, "{piece} samples");
            }
        }
    }

    #[test]
    fn a_song_is_handed_on_to_its_last_sample() {
        let step = step(RATE);
        let lengths = [0, 1, 10, step - 1, step, step + 1, 2 * step, 2 * step + 500, 100_000, 100_300, 100_600, 100_900, 200_000];
        for speed in [0.92, 1.08] {
            for (hold, glide) in [(60.0, 16.0), (0.5, 60.0), (1.0, 1.0), (0.0, 0.01)] {
                let tempo = Tempo { speed, hold, glide };
                for frames in lengths {
                    let source = noise(frames);
                    let out = stretched(RATE, tempo, &source, 2304);
                    let expected = heard(tempo, frames as f64 / f64::from(RATE)) * f64::from(RATE);
                    assert!((out.len() as f64 / 2.0 - expected).abs() <= step as f64, "{tempo:?}, {frames}: {} of {expected}", out.len() / 2);
                    let last = frames.min(100) * 2;
                    let ends = out[out.len() - last..].iter().zip(&source[source.len() - last..]);
                    assert!(ends.clone().all(|(a, b)| (a - b).abs() < 0.02), "{tempo:?}, {frames}: {ends:?}");
                }
            }
        }
    }

    #[test]
    fn it_never_holds_more_than_a_second() {
        for rate in [8000, RATE, 192_000] {
            let mut stretch = Stretch::new(rate, Tempo { speed: 1.08, hold: 2.0, glide: 2.0 });
            let mut out = Vec::new();
            for piece in noise(rate as usize * 6).chunks(65_536) {
                stretch.push(piece, &mut out);
                assert!(stretch.buffer.capacity() <= rate as usize * 2, "{} samples at {rate} Hz", stretch.buffer.capacity());
            }
        }
        let mut stretch = Stretch::new(RATE, Tempo { speed: 1.08, hold: 600.0, glide: 0.0 });
        let (mut pushed, mut out) = (0, Vec::new());
        for piece in noise(RATE as usize * 3).chunks(1000) {
            stretch.push(piece, &mut out);
            pushed += piece.len();
            let place = out.len() as f64 / 2.0 * 1.08;
            assert!(pushed as f64 / 2.0 - place < f64::from(RATE) * 0.1, "{pushed} samples in, {} out", out.len());
        }
        assert_ne!(out[..], noise(RATE as usize * 3)[..out.len()]);
    }

    #[test]
    fn odd_numbers_neither_panic_nor_hang() {
        let source = noise(30_000);
        let odd = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0, 0.0, 1e-300, 0.01, 0.5, 2.0, 50.0, 1e300];
        for rate in [0, 1, 40, 8000, RATE, u32::MAX] {
            for speed in odd {
                for (hold, glide) in [(0.0, 0.0), (0.1, 0.1), (0.1, 0.0), (f64::NAN, 0.2), (0.2, f64::NAN), (-1.0, 3.0), (f64::INFINITY, 1.0), (0.1, f64::INFINITY)] {
                    let out = stretched(rate, Tempo { speed, hold, glide }, &source, 2304);
                    assert!((1..=source.len() * 3).contains(&out.len()), "{rate} {speed} {hold} {glide}: {}", out.len());
                    assert!(out.iter().all(|sample| sample.abs() <= 1.0));
                }
            }
        }
        let broken = stretched(RATE, Tempo { speed: 1.08, hold: 9.0, glide: 0.0 }, &[f32::NAN; 60_000], 2304);
        assert!(broken.len() > 50_000);
    }

    #[test]
    #[ignore = "measures, in a release build: --nocapture"]
    fn how_long_it_takes() {
        for rate in [RATE, 192_000] {
            for (name, source) in [("noise", noise(rate as usize * 30)), ("tone", stereo(rate, 30.0, |t| (t * 220.0 * TAU).sin()))] {
                let tempo = Tempo { speed: 1.08, hold: 60.0, glide: 0.0 };
                let times: Vec<f64> = (0..5)
                    .map(|_| {
                        let began = std::time::Instant::now();
                        std::hint::black_box(stretched(rate, tempo, &source, 8192));
                        began.elapsed().as_secs_f64()
                    })
                    .collect();
                let slowest = times.iter().fold(0.0, |a: f64, &b| a.max(b));
                println!("{rate} Hz, {name}: {:.1} ms for 30 s, {:.3} % of real time (slowest of 5)", slowest * 1000.0, slowest / 30.0 * 100.0);
            }
        }
    }
}
