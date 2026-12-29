//! Where the song is for the ear, from one frame to the next.

use std::time::{Duration, Instant};

/// A difference to what is heard shrinks to a third in this many seconds.
const CATCH_UP: f64 = 0.3;
/// The most that the shown time runs faster or slower than the real one to get there.
const HASTE: f64 = 0.2;
/// Seconds: what is further off than this did not play on, it is somewhere else.
const JUMP: f64 = 0.5;
/// How long the shown time runs on without a report.
const PATIENCE: f64 = 0.6;
/// Seconds from a report to its sound, for an output that does not tell the time.
const USUAL_DELAY: Duration = Duration::from_millis(60);
/// A report that is heard later than this has a wrong date: AirPlay's 2 s are the longest delay of a real output.
const LONGEST_DELAY: Duration = Duration::from_secs(3);

/// The player reports five times a second, but counts whole output buffers, so that its place alone would
/// jump by up to 50 ms. Each report is therefore dated with the time at which its place is heard.
#[derive(Default)]
pub struct Heard {
    /// The place that was given last, by a report or otherwise.
    position: f64,
    /// Where the song was put or went on after a standstill: nothing before that is heard.
    from: f64,
    report: Option<Report>,
    date: Option<(f64, Instant)>,
    shown: f64,
    stepped: Option<Instant>,
    /// The start that is planned, or was last: nothing is heard before it.
    starts: Option<Instant>,
    /// Between two frames the shown time has run.
    is_running: bool,
    /// How much faster than usual the song runs: 0 at its own tempo.
    faster: f64,
}

#[derive(Clone, Copy)]
struct Report {
    position: f64,
    /// When `position` is heard. `None` until it is known.
    at: Option<Instant>,
    is_dated: bool,
    /// The player got no further since the report before, so nothing after `position` is heard.
    stands: bool,
}

impl Report {
    fn heard(&self, now: Instant, speed: f64) -> Option<f64> {
        let at = self.at?;
        let since = now.saturating_duration_since(at).as_secs_f64() - at.saturating_duration_since(now).as_secs_f64();
        Some(self.position + since.min(if self.stands { 0.0 } else { PATIENCE }) * speed)
    }
}

impl Heard {
    /// `position` is heard at `at`. Belongs to the report that comes next.
    pub fn date(&mut self, position: f64, at: Instant) {
        self.date = Some((position, at));
    }

    /// The app's place in the song. If no report has brought it, the song was put there.
    pub fn follow(&mut self, position: f64) {
        if position != self.position {
            self.put(position);
        }
    }

    pub fn put(&mut self, position: f64) {
        *self = Self { position, from: position, shown: position, stepped: self.stepped, starts: self.starts, ..Self::default() };
    }

    /// `speed` is 1 unless a mix has changed the tempo of the song.
    pub fn runs_at(&mut self, speed: f64) {
        self.faster = speed - 1.0;
    }

    /// The song stands where it is and will be heard at `at`, or nothing is planned any more.
    pub fn plan(&mut self, at: Option<Instant>) {
        self.starts = at;
    }

    pub fn report(&mut self, position: f64, now: Instant) {
        let date = self.date.take().filter(|(of, _)| *of == position).map(|(_, at)| at);
        let date = date.map(|at| if at.saturating_duration_since(now) > LONGEST_DELAY { now + USUAL_DELAY } else { at });
        let last = self.report;
        if date.is_none() && (position - self.shown).abs() > JUMP {
            self.put(position);
        }
        self.position = position;
        // The player also reports without a date when it is sent to another place. Only an output that never tells
        // the time does so twice.
        let estimate = last.filter(|last| !last.is_dated && last.position != position).map(|_| now + USUAL_DELAY);
        let at = date.or(estimate).map(|at| self.starts.map_or(at, |starts| at.max(starts)));
        // An output that rests for a while says the same again, with the same date. The first report whose date has
        // passed is not enough: some outputs tell the time inexactly.
        let is_over = at.is_some_and(|at| at <= now);
        let is_later = |last: &Report| last.at.is_none_or(|before| at.is_none_or(|at| at > before));
        let stands = last.is_some_and(|last| last.position == position && (is_over || is_later(&last)));
        self.is_running &= !stands;
        if let Some(heard) = self.report.filter(|last| last.stands && !stands).and_then(|last| last.heard(now, 1.0 + self.faster)) {
            self.from = self.from.max(heard);
        }
        let at = if stands { last.and_then(|last| last.at) } else { at };
        self.report = Some(Report { position, at, is_dated: date.is_some(), stands });
    }

    /// The place to show at `now`. `runs`: the song moves on by itself.
    pub fn step(&mut self, now: Instant, runs: bool) -> f64 {
        let speed = 1.0 + self.faster;
        let passed = self.stepped.map_or(0.0, |last| now.saturating_duration_since(last).as_secs_f64()) * speed;
        self.stepped = self.stepped.max(Some(now));
        if !runs {
            // it says nothing about the time after the pause
            self.report = None;
        }
        let Some(heard) = self.report.and_then(|report| report.heard(now, speed)) else {
            self.is_running = false;
            return self.shown;
        };
        let goal = heard.max(self.from);
        if (goal - self.shown - passed).abs() > JUMP {
            self.shown = goal;
        } else if self.is_running {
            let (next, most) = (self.shown + passed, HASTE * passed);
            self.shown = next + ((goal - next) * (1.0 - (-passed / CATCH_UP).exp())).clamp(-most, most);
        } else if heard > self.shown {
            self.is_running = true;
            self.shown = heard.min(self.shown + passed);
        }
        self.shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;
    const BUFFER: f64 = 2048.0 / RATE;
    const LATENCY: f64 = 0.047;
    /// Of loudspeakers without a wire.
    const LONG_LATENCY: f64 = 0.8;

    /// A player that fills whole buffers and reports as `audio::Engine` does, and a window that draws.
    struct Player {
        heard: Heard,
        start: Instant,
        /// The seconds since `start`.
        now: f64,
        /// The end of what is in the output, in the song, and when that buffer was asked for.
        position: f64,
        filled_at: f64,
        next_report: f64,
        latency: f64,
        buffer: f64,
        is_dated: bool,
        /// The output asks for no buffer before that.
        rests_until: f64,
        /// Whether there is sound to fill the buffers with.
        is_fed: bool,
        runs: bool,
        gap: f64,
        /// How fast the song runs in a mix.
        speed: f64,
    }

    impl Player {
        fn at(position: f64) -> Self {
            let mut heard = Heard::default();
            heard.follow(position);
            let start = Instant::now() + Duration::from_secs(10);
            Self { heard, start, now: 0.0, position, filled_at: 0.0, next_report: 0.0, latency: LATENCY, buffer: BUFFER, is_dated: true, rests_until: 0.0, is_fed: true, runs: true, gap: 1.0 / 240.0, speed: 1.0 }
        }

        fn instant(&self, at: f64) -> Instant {
            self.start + Duration::from_secs_f64(at)
        }

        /// Frames for so long: the real time, what is shown and what is heard then.
        fn play(&mut self, seconds: f64) -> Vec<[f64; 3]> {
            let end = self.now + seconds;
            let mut frames = Vec::new();
            while self.now < end {
                self.now += self.gap;
                if self.now < self.rests_until {
                    // what it has is played, and what comes next is heard after the rest
                    self.rest(&mut frames);
                    continue;
                }
                while self.filled_at + self.buffer <= self.now {
                    self.filled_at += self.buffer;
                    if self.is_fed && self.runs {
                        self.position += self.buffer * self.speed;
                    }
                }
                let audible_at = self.filled_at + self.latency + self.buffer;
                if self.runs && self.now >= self.next_report {
                    // the engine looks every 25 ms
                    self.next_report = self.now + 0.2 + 0.025 * (self.now * 7.3).fract();
                    if self.is_dated {
                        self.heard.date(self.position, self.instant(audible_at));
                    }
                    self.heard.report(self.position, self.instant(self.now));
                }
                self.heard.runs_at(self.speed);
                let shown = self.heard.step(self.instant(self.now), self.runs);
                frames.push([self.now, shown, self.position - (audible_at - self.now) * self.speed]);
            }
            frames
        }

        /// A frame while the output asks for nothing: the engine says the same again.
        fn rest(&mut self, frames: &mut Vec<[f64; 3]>) {
            let ends_at = self.filled_at + self.latency + self.buffer;
            if self.now >= self.next_report {
                self.next_report = self.now + 0.2;
                self.heard.date(self.position, self.instant(ends_at));
                self.heard.report(self.position, self.instant(self.now));
            }
            let shown = self.heard.step(self.instant(self.now), self.runs);
            frames.push([self.now, shown, self.position - (ends_at - self.now).max(0.0)]);
            if self.now + self.gap >= self.rests_until {
                self.filled_at = self.now;
            }
        }
    }

    /// By how many seconds the shown time moves more than the real one, from frame to frame.
    fn slips(frames: &[[f64; 3]]) -> Vec<f64> {
        frames.windows(2).map(|pair| (pair[1][1] - pair[0][1]) - (pair[1][0] - pair[0][0])).collect()
    }

    fn largest(values: impl IntoIterator<Item = f64>) -> f64 {
        values.into_iter().map(f64::abs).fold(0.0, f64::max)
    }

    fn off(frames: &[[f64; 3]]) -> f64 {
        largest(frames.iter().map(|[_, shown, heard]| shown - heard))
    }

    #[track_caller]
    fn never_goes_back(frames: &[[f64; 3]]) {
        let back = frames.windows(2).find(|pair| pair[1][1] < pair[0][1]);
        assert!(back.is_none(), "{back:?}");
    }

    #[test]
    fn whole_buffers_move_the_song_evenly() {
        for gap in [1.0 / 240.0, 1.0 / 165.0, 1.0 / 60.0, 1.0 / 30.0] {
            let mut player = Player { gap, ..Player::at(100.0) };
            player.play(1.0);
            let frames = player.play(18.0);
            let slip = largest(slips(&frames));
            assert!(slip < 1e-3, "{gap}: a frame is {:.1} ms off", slip * 1e3);
            assert!(off(&frames) < 2e-3, "{gap}: {:.1} ms from what is heard", off(&frames) * 1e3);
            never_goes_back(&frames);
        }
    }

    #[test]
    fn a_song_at_another_tempo_is_shown_where_it_is_heard() {
        for speed in [0.92, 1.08] {
            for gap in [1.0 / 240.0, 1.0 / 30.0, 0.2] {
                // it takes over in the middle of a mix, and glides back to its own tempo
                let mut player = Player { gap, speed, ..Player::at(21.5) };
                let mut frames = player.play(8.0);
                for step in 0..160 {
                    player.speed = speed + (1.0 - speed) * f64::from(step) / 160.0;
                    frames.extend(player.play(0.1));
                }
                player.speed = 1.0;
                frames.extend(player.play(4.0));
                never_goes_back(&frames);
                let settled = &frames[(1.0 / gap) as usize..];
                assert!(off(settled) < 0.01, "{speed}, {gap}: {:.1} ms from what is heard", off(settled) * 1e3);
            }
        }
    }

    #[test]
    fn an_output_without_dates_moves_evenly_too() {
        let mut player = Player { is_dated: false, ..Player::at(0.0) };
        player.play(2.0);
        let frames = player.play(18.0);
        assert!(largest(slips(&frames)) < 1e-3, "{}", largest(slips(&frames)));
        assert!(off(&frames) < 0.05, "{}", off(&frames));
        never_goes_back(&frames);
    }

    #[test]
    fn nothing_moves_before_it_is_heard() {
        for (what, position) in [("the start", 0.0), ("a restored song", 80.0)] {
            let mut player = Player::at(position);
            let frames = player.play(3.0);
            never_goes_back(&frames);
            let moving = frames.iter().find(|[_, shown, _]| *shown > position).unwrap();
            assert!((moving[0] - (LATENCY + BUFFER)).abs() < 0.03, "{what}: {moving:?}");
            assert!(largest(slips(&frames)[..].iter().copied().skip(60)) < 1e-3, "{what}");
        }
    }

    #[test]
    fn a_planned_start_stands_until_it_is_heard() {
        let mut player = Player { is_fed: false, ..Player::at(50.0) };
        let starts = 24.0 * BUFFER + LATENCY;
        player.heard.plan(Some(player.instant(starts)));
        // the song is loaded only then
        player.position = 100.0;
        player.heard.put(100.0);
        let mut frames = player.play(23.5 * BUFFER);
        player.is_fed = true;
        frames.extend(player.play(3.0));
        let begins = frames.iter().position(|[now, _, _]| *now > starts).unwrap();
        assert!(frames[..begins].iter().all(|[_, shown, _]| *shown == 100.0), "{:?}", frames[begins - 1]);
        assert!(off(&frames[begins..]) < 5e-3, "{}", off(&frames[begins..]));
        never_goes_back(&frames);
    }

    #[test]
    fn a_latency_that_no_output_has_is_not_believed() {
        let mut player = Player::at(100.0);
        let mut frames = player.play(3.0);
        for latency in [5.0, 20.0, LATENCY] {
            player.latency = latency;
            let more = player.play(3.0);
            let last = more.last().unwrap()[1];
            assert!((player.position - 0.15..player.position).contains(&last), "{latency}: {last} of {}", player.position);
            frames.extend(more);
        }
        never_goes_back(&frames);

        let mut player = Player { latency: 2.0, ..Player::at(100.0) };
        player.play(4.0);
        assert!(off(&player.play(3.0)) < 3e-3, "over the network it takes that long");
    }

    #[test]
    fn a_seek_is_there_at_once_and_stands_until_it_is_heard() {
        for latency in [LATENCY, LONG_LATENCY] {
            let mut player = Player { latency, ..Player::at(100.0) };
            player.play(2.0);
            for (place, is_told) in [(150.0, true), (20.0, true), (20.4, true), (90.0, false)] {
                player.position = place;
                if is_told {
                    player.heard.follow(place);
                }
                // the player says at once where it was sent to
                player.heard.report(place, player.instant(player.now));
                let frames = player.play(3.0);
                let is_early = |[_, shown, heard]: &&[f64; 3]| *shown > place && *heard < place - 2e-3;
                assert_eq!((frames[0][1], frames.iter().find(is_early)), (place, None), "{latency}");
                never_goes_back(&frames);
                assert!(off(&frames[600..]) < 5e-3, "{latency}: {}", off(&frames[600..]));
            }
        }
    }

    #[test]
    fn a_pause_and_a_resume_take_nothing_back() {
        let mut player = Player::at(100.0);
        player.play(2.0);
        player.runs = false;
        let paused = player.play(3.0);
        assert_eq!(paused[0][1], paused.last().unwrap()[1]);
        player.runs = true;
        // the window can draw before the player has said anything new
        assert_eq!(player.heard.step(player.instant(player.now + player.gap), true), paused[0][1]);
        let resumed = player.play(3.0);
        never_goes_back(&[&paused[..], &resumed[..]].concat());
        assert!(largest(slips(&resumed)) < 5e-3, "{}", largest(slips(&resumed)));
        assert!(off(&resumed[480..]) < 3e-3, "{}", off(&resumed[480..]));
    }

    #[test]
    fn a_song_without_data_stands_and_goes_on_without_a_step() {
        for latency in [LATENCY, LONG_LATENCY] {
            let mut player = Player { latency, ..Player::at(100.0) };
            player.play(2.0);
            player.is_fed = false;
            let dry = player.play(3.0);
            assert_eq!(dry[300][1], dry.last().unwrap()[1], "{latency}: it runs on without sound");
            let off_by = dry.last().unwrap()[1] - player.position;
            assert!((-5e-3..0.3).contains(&off_by), "{latency}: {off_by}");
            player.is_fed = true;
            let fed = player.play(3.0);
            never_goes_back(&[&dry[..], &fed[..]].concat());
            assert!(off(&fed[480..]) < 3e-3, "{latency}: {}", off(&fed[480..]));
        }
    }

    #[test]
    fn an_output_that_rests_after_the_first_buffers_takes_nothing_back() {
        for (before, latency) in [(3.0 * BUFFER, LATENCY), (3.0 * BUFFER, 0.0), (2.0, LATENCY), (2.0, LONG_LATENCY)] {
            for rest in [0.5, 0.9, 1.2, 1.6] {
                let mut player = Player { latency, ..Player::at(100.0) };
                let mut frames = player.play(before);
                player.rests_until = player.now + latency + rest;
                frames.extend(player.play(6.0));
                never_goes_back(&frames);
                // what was heard before the silence stays heard
                let ahead = frames.iter().scan(100.0f64, |most, [_, shown, heard]| {
                    *most = most.max(*heard);
                    Some(shown - *most)
                });
                let ahead = ahead.fold(0.0, f64::max);
                assert!(ahead < JUMP, "{latency}, {rest}: {ahead} s ahead of the sound");
                assert!(off(&frames[frames.len() - 240..]) < 5e-3, "{latency}, {rest}: {}", off(&frames[frames.len() - 240..]));
            }
        }
    }

    #[test]
    fn another_output_shifts_the_time_without_a_visible_step() {
        for latency in [0.0, 0.2] {
            let mut player = Player::at(100.0);
            player.play(2.0);
            (player.latency, player.buffer) = (latency, 0.01);
            let frames = player.play(4.0);
            never_goes_back(&frames);
            assert!(largest(slips(&frames)) < HASTE * player.gap + 1e-6, "{latency}: {}", largest(slips(&frames)));
            assert!(off(&frames[720..]) < 3e-3, "{latency}: {}", off(&frames[720..]));
        }
    }

    #[test]
    fn buffers_longer_than_the_time_between_two_reports_are_no_standstill() {
        let mut player = Player { buffer: 0.37, ..Player::at(100.0) };
        player.play(3.0);
        let frames = player.play(10.0);
        assert!(largest(slips(&frames)) < 1e-3, "{}", largest(slips(&frames)));
    }

    #[test]
    fn a_window_that_was_hidden_shows_the_right_place_at_once() {
        let mut player = Player { gap: 0.5, ..Player::at(100.0) };
        player.play(20.0);
        player.gap = 1.0 / 240.0;
        let frames = player.play(1.0);
        assert!(off(&frames) < 5e-3, "{}", off(&frames));
    }

    #[test]
    fn a_player_that_says_nothing_more_stops_the_time() {
        let mut player = Player::at(100.0);
        player.play(2.0);
        let last = player.position;
        for second in 1..5 {
            let shown = player.heard.step(player.instant(player.now + f64::from(second)), true);
            assert!(shown < last + 1.0, "{shown}");
        }
    }
}
