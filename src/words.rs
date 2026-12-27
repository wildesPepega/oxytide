//! Whose lyrics a song shows, TIDAL's or LRCLIB's, and when LRCLIB may be asked about it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::lrclib::{Answer, Record};
use crate::lru::Lru;
use crate::model::Lyrics;
use crate::onsets::{self, Curve};

const ANSWERS: usize = 64;
const VERDICTS: usize = 512;
/// A curve of a song of 20 minutes takes half a megabyte.
const CURVES: usize = 8;

const MISSING_FOR: Duration = Duration::from_secs(6 * 60 * 60);
const UNANSWERED: Duration = Duration::from_secs(90);
const AFTER_FAILURE: Duration = Duration::from_secs(60);
const FAILURES: u8 = 4;
/// Between two requests for one song, also when the first was withdrawn.
const BETWEEN: Duration = Duration::from_secs(10);
/// So long after it began to play a song without lyrics at TIDAL may be asked about.
const SETTLED: Duration = Duration::from_secs(2);
/// TIDAL's lines are held back for this long at the start of a song while LRCLIB is asked.
const HELD_BACK: Duration = Duration::from_millis(1500);

/// What TIDAL has for a song.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tidal {
    NotYet,
    /// The request failed, so what TIDAL has is not known.
    Failed,
    Nothing,
    Text,
    Lines,
}

impl Tidal {
    pub fn of(answer: Option<&Lyrics>) -> Self {
        match answer {
            None => Self::NotYet,
            Some(lyrics) if !lyrics.synced.is_empty() => Self::Lines,
            Some(lyrics) if !lyrics.plain.trim().is_empty() => Self::Text,
            Some(_) => Self::Nothing,
        }
    }
}

/// Whose lyrics are shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shown {
    /// Nobody's yet: what is there stays.
    Wait,
    Tidal,
    /// LRCLIB's lines or text.
    Lrclib,
    /// LRCLIB's lines with the times of their words.
    Words,
}

struct Asked {
    song: u64,
    at: Instant,
    /// Another song has been the current one since.
    is_past: bool,
}

#[derive(Default)]
struct Past {
    asked: Option<Instant>,
    failures: u8,
    failed: Option<Instant>,
    missing: Option<Instant>,
}

/// What LRCLIB has answered in this run, and whether its words fit the sound.
pub struct Book {
    answers: Lru<u64, Box<Record>>,
    /// Of songs that had both an answer with words and a curve.
    verdicts: Lru<u64, bool>,
    curves: Lru<u64, Curve>,
    past: HashMap<u64, Past>,
    /// The last request, as long as it can still be answered.
    asked: Option<Asked>,
    /// LRCLIB wants no request before this.
    quiet_until: Option<Instant>,
    /// The current song, and since when it is.
    current: Option<(u64, Instant)>,
    /// The last song that played, and since when. A pause does not end that.
    played: Option<(u64, Instant)>,
    /// How much time has passed here: in a test, as much as it says.
    #[cfg(test)]
    pub clock: Duration,
}

impl Default for Book {
    fn default() -> Self {
        Self {
            answers: Lru::new(ANSWERS),
            verdicts: Lru::new(VERDICTS),
            curves: Lru::new(CURVES),
            past: HashMap::new(),
            asked: None,
            quiet_until: None,
            current: None,
            played: None,
            #[cfg(test)]
            clock: Duration::ZERO,
        }
    }
}

impl Book {
    #[cfg(not(test))]
    fn now(&self) -> Instant {
        Instant::now()
    }

    #[cfg(test)]
    fn now(&self) -> Instant {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *START.get_or_init(Instant::now) + self.clock
    }

    /// Whether something that happened at `since` is at least this long ago, or never happened.
    fn is_over(&self, since: Option<Instant>, length: Duration) -> bool {
        since.is_none_or(|since| self.now().saturating_duration_since(since) >= length)
    }

    fn is_quiet(&self) -> bool {
        self.quiet_until.is_some_and(|until| self.now() < until)
    }

    /// `song`: the current one.
    pub fn follow(&mut self, song: Option<u64>) {
        self.answers.next_frame();
        self.verdicts.next_frame();
        self.curves.next_frame();
        let now = self.now();
        if self.current.map(|(current, _)| current) != song {
            self.current = song.map(|song| (song, now));
            if let Some(asked) = &mut self.asked {
                asked.is_past = true;
            }
        }
        if let Some(asked) = self.asked.take_if(|asked| now.saturating_duration_since(asked.at) >= UNANSWERED) {
            self.fail(asked.song);
        }
    }

    /// It can be heard now.
    pub fn note_playing(&mut self, song: u64) {
        if self.played.is_none_or(|(played, _)| played != song) {
            self.played = Some((song, self.now()));
        }
    }

    fn fail(&mut self, song: u64) {
        let now = self.now();
        let past = self.past.entry(song).or_default();
        past.failures += 1;
        past.failed = Some(now);
    }

    pub fn put_curve(&mut self, song: u64, curve: Curve) {
        if self.is_open(song) {
            self.curves.insert(song, curve, 1);
            self.check(song);
        }
    }

    pub fn answered(&mut self, song: u64, answer: Answer) {
        self.asked.take_if(|asked| asked.song == song);
        match answer {
            Answer::Found(record) => {
                if record.words.is_none() {
                    self.curves.remove(&song);
                }
                for dropped in self.answers.insert(song, record, 1) {
                    // LRCLIB is asked for its words again only with a new curve
                    if self.verdicts.get(&dropped) == Some(&true) {
                        self.verdicts.remove(&dropped);
                    }
                }
                self.check(song);
            }
            Answer::Missing => {
                self.curves.remove(&song);
                self.past.entry(song).or_default().missing = Some(self.now());
            }
            Answer::Wait(rest) => self.quiet_until = Some(self.now() + rest),
            Answer::Failed => self.fail(song),
        }
    }

    /// Gives the verdict once there is all it takes.
    fn check(&mut self, song: u64) {
        let Some(words) = self.answers.get(&song).and_then(|record| record.words.as_ref()) else { return };
        let Some(curve) = self.curves.get(&song) else { return };
        let is_accepted = onsets::accepts(curve, &words.starts, words.short_gaps);
        log::info!("LRCLIB: the word times of song {song} {} its sound", if is_accepted { "fit" } else { "do not fit" });
        self.curves.remove(&song);
        self.verdicts.insert(song, is_accepted, 1);
    }

    /// Whether a curve could still change what is shown for this song.
    fn is_open(&self, song: u64) -> bool {
        let is_missing = self.past.get(&song).is_some_and(|past| past.missing.is_some() && !self.is_over(past.missing, MISSING_FOR));
        let has_no_words = self.answers.get(&song).is_some_and(|record| record.words.is_none());
        !self.verdicts.contains_key(&song) && !has_no_words && !is_missing
    }

    pub fn wants_onsets(&self, song: u64) -> bool {
        self.is_open(song) && !self.curves.contains_key(&song)
    }

    fn is_asked(&self, song: u64) -> bool {
        self.asked.as_ref().is_some_and(|asked| asked.song == song && !asked.is_past)
    }

    #[cfg(test)]
    pub fn has_curve(&self, song: u64) -> bool {
        self.curves.contains_key(&song)
    }

    /// Whether this song may be named to LRCLIB now, as far as what has happened in this run decides that.
    pub fn may_ask(&self, song: u64, tidal: Tidal) -> bool {
        let Some((_, since)) = self.played.filter(|(played, _)| *played == song) else { return false };
        let is_current = self.current.is_some_and(|(current, _)| current == song);
        let may_try = self.past.get(&song).is_none_or(|past| {
            past.failures < FAILURES && self.is_over(past.asked, BETWEEN) && self.is_over(past.failed, AFTER_FAILURE) && self.is_over(past.missing, MISSING_FOR)
        });
        let has_reason = self.curves.contains_key(&song) || tidal == Tidal::Nothing && self.is_over(Some(since), SETTLED);
        is_current && has_reason && may_try && !self.is_asked(song) && !self.is_quiet() && !self.answers.contains_key(&song)
    }

    pub fn note_asked(&mut self, song: u64) {
        let at = self.now();
        self.asked = Some(Asked { song, at, is_past: false });
        self.past.entry(song).or_default().asked = Some(at);
    }

    /// The song of the last request, if an answer can still come.
    pub fn waits_for(&self) -> Option<u64> {
        self.asked.as_ref().map(|asked| asked.song)
    }

    pub fn note_withdrawn(&mut self) {
        self.asked = None;
    }

    pub fn choose(&self, song: u64, tidal: Tidal) -> Shown {
        let has_answer = self.answers.get(&song).is_some();
        if has_answer && self.verdicts.get(&song) == Some(&true) {
            return Shown::Words;
        }
        if has_answer && tidal == Tidal::Nothing {
            return Shown::Lrclib;
        }
        let has_begun = self.current.is_some_and(|(current, since)| current == song && !self.is_over(Some(since), HELD_BACK));
        let waits_to_play = self.curves.contains_key(&song) && self.played.is_none_or(|(played, _)| played != song);
        if tidal == Tidal::NotYet || (self.is_asked(song) || waits_to_play) && has_begun && !self.is_quiet() { Shown::Wait } else { Shown::Tidal }
    }

    /// Those of LRCLIB, if `shown` are its own.
    pub fn lyrics(&self, song: u64, shown: Shown) -> Option<Lyrics> {
        let lyrics = &self.answers.get(&song)?.lyrics;
        match shown {
            Shown::Words => Some(lyrics.clone()),
            Shown::Lrclib => Some(Lyrics { plain: lyrics.plain.clone(), synced: lyrics.synced.clone(), word_times: Vec::new() }),
            Shown::Wait | Shown::Tidal => None,
        }
    }

    /// Forgets the lyrics. When which song was asked about stays, so that LRCLIB is not asked again at once.
    pub fn clear(&mut self) {
        self.answers.clear();
        self.verdicts.clear();
        self.curves.clear();
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::lrclib::Words;

    const SONG: u64 = 7;
    const TIDAL: [Tidal; 4] = [Tidal::NotYet, Tidal::Nothing, Tidal::Text, Tidal::Lines];

    /// Uneven, so that no other shift fits as well.
    pub fn starts() -> Vec<f64> {
        (0..40).map(|i| 0.2 + f64::from(i) * 0.5 + f64::from(i * i % 7) * 0.03).collect()
    }

    /// The sound of a song whose words start at [`starts`].
    pub fn curve() -> Curve {
        Curve::with_beginnings(&starts(), 30.0)
    }

    /// One line per word, which LRCLIB calls "Word 0" and so on. They fit [`curve`] if `is_right`.
    pub fn with_words(is_right: bool) -> Answer {
        let starts: Vec<f64> = starts().into_iter().map(|start| if is_right { start } else { start + 0.3 }).collect();
        let synced = starts.iter().enumerate().map(|(i, &start)| (start, format!("Word{i}"))).collect();
        let word_times = starts.iter().map(|&start| vec![(start, start + 0.2)]).collect();
        let words = Words { starts, short_gaps: 0.0 };
        Answer::Found(Box::new(Record { lyrics: Lyrics { plain: "Word0".into(), synced, word_times }, words: Some(words) }))
    }

    pub fn with_lines() -> Answer {
        let lyrics = Lyrics { plain: String::new(), synced: vec![(0.0, "Of LRCLIB".into())], word_times: Vec::new() };
        Answer::Found(Box::new(Record { lyrics, words: None }))
    }

    /// The song became the current one just now, and plays.
    fn begun() -> Book {
        let mut book = Book::default();
        book.follow(Some(SONG));
        book.note_playing(SONG);
        book
    }

    fn pass(book: &mut Book, seconds: f64) {
        book.clock += Duration::from_secs_f64(seconds);
        let current = book.current.map(|(song, _)| song);
        book.follow(current);
    }

    /// So far that LRCLIB may be asked.
    fn ready() -> Book {
        let mut book = begun();
        book.put_curve(SONG, curve());
        assert!(book.may_ask(SONG, Tidal::Lines));
        book
    }

    fn asked() -> Book {
        let mut book = ready();
        book.note_asked(SONG);
        book
    }

    #[test]
    fn what_tidal_has() {
        let lyrics = |plain: &str, synced: &[(f64, &str)]| Lyrics { plain: plain.into(), synced: synced.iter().map(|&(at, line)| (at, line.into())).collect(), word_times: Vec::new() };
        assert_eq!(Tidal::of(None), Tidal::NotYet);
        assert_eq!(Tidal::of(Some(&lyrics(" \n", &[]))), Tidal::Nothing);
        assert_eq!(Tidal::of(Some(&lyrics("la", &[]))), Tidal::Text);
        assert_eq!(Tidal::of(Some(&lyrics("la", &[(0.0, "la")]))), Tidal::Lines);
    }

    #[test]
    fn whose_lyrics_are_shown() {
        use Shown::{Lrclib, Tidal as OfTidal, Wait, Words};
        type State = (&'static str, fn() -> Book, [Shown; 4]);
        fn answered(answer: Answer) -> Book {
            let mut book = asked();
            book.answered(SONG, answer);
            book
        }
        // the answers of TIDAL: not yet, nothing, text, lines
        let states: [State; 9] = [
            ("not asked", begun, [Wait, OfTidal, OfTidal, OfTidal]),
            ("asked 1 s ago", || { let mut book = asked(); pass(&mut book, 1.0); book }, [Wait; 4]),
            ("asked 2 s ago", || { let mut book = asked(); pass(&mut book, 2.0); book }, [Wait, OfTidal, OfTidal, OfTidal]),
            ("missing", || answered(Answer::Missing), [Wait, OfTidal, OfTidal, OfTidal]),
            ("failed", || answered(Answer::Failed), [Wait, OfTidal, OfTidal, OfTidal]),
            ("a record without words", || answered(with_lines()), [Wait, Lrclib, OfTidal, OfTidal]),
            ("words refused", || answered(with_words(false)), [Wait, Lrclib, OfTidal, OfTidal]),
            ("words accepted", || answered(with_words(true)), [Words; 4]),
            ("LRCLIB wants to be left alone", || answered(Answer::Wait(Duration::from_secs(60))), [Wait, OfTidal, OfTidal, OfTidal]),
        ];
        for (what, state, wanted) in states {
            let book = state();
            assert_eq!(TIDAL.map(|tidal| book.choose(SONG, tidal)), wanted, "{what}");
        }
    }

    #[test]
    fn words_without_a_curve_are_not_shown() {
        let mut book = begun();
        book.answered(SONG, with_words(true));
        assert_eq!(TIDAL.map(|tidal| book.choose(SONG, tidal)), [Shown::Wait, Shown::Lrclib, Shown::Tidal, Shown::Tidal]);
        assert!(book.wants_onsets(SONG));
        book.put_curve(SONG, curve());
        assert_eq!(TIDAL.map(|tidal| book.choose(SONG, tidal)), [Shown::Words; 4]);
    }

    #[test]
    fn tidals_lines_are_held_back_only_at_the_start_of_a_song() {
        let mut book = ready();
        pass(&mut book, 1.4);
        book.note_asked(SONG);
        assert_eq!(book.choose(SONG, Tidal::Lines), Shown::Wait);
        pass(&mut book, 0.1);
        assert_eq!(book.choose(SONG, Tidal::Lines), Shown::Tidal);

        // LRCLIB says at another song that it wants to be left alone
        let mut book = asked();
        book.answered(8, Answer::Wait(Duration::from_secs(60)));
        assert_eq!(book.choose(SONG, Tidal::Lines), Shown::Tidal);
    }

    #[test]
    fn word_times_are_only_in_lyrics_whose_words_are_shown() {
        let mut book = asked();
        book.answered(SONG, with_words(true));
        let [lines, words] = [Shown::Lrclib, Shown::Words].map(|shown| book.lyrics(SONG, shown).unwrap());
        assert_eq!(lines.synced, words.synced);
        assert_eq!((lines.word_times.len(), words.word_times.len()), (0, 40));
        assert!(book.lyrics(8, Shown::Words).is_none());
    }

    #[test]
    fn each_condition_alone_keeps_lrclib_from_being_asked() {
        type Change = (&'static str, fn(&mut Book));
        let changes: [Change; 10] = [
            ("it has not played", |book| book.played = None),
            ("another song", |book| book.follow(Some(8))),
            ("no song", |book| book.follow(None)),
            ("an answer", |book| book.answered(SONG, with_lines())),
            ("not found", |book| book.answered(SONG, Answer::Missing)),
            ("a failure", |book| book.answered(SONG, Answer::Failed)),
            ("a wait", |book| book.answered(SONG, Answer::Wait(Duration::from_secs(60)))),
            ("a wait at another song", |book| book.answered(8, Answer::Wait(Duration::from_secs(60)))),
            ("it is asked", |book| book.note_asked(SONG)),
            ("no curve", |book| book.curves.clear()),
        ];
        for (what, change) in changes {
            let mut book = ready();
            change(&mut book);
            assert!(!book.may_ask(SONG, Tidal::Lines), "{what}");
        }
    }

    #[test]
    fn without_lyrics_at_tidal_no_curve_is_needed_after_two_seconds() {
        let mut book = begun();
        pass(&mut book, 1.9);
        assert!(TIDAL.iter().all(|&tidal| !book.may_ask(SONG, tidal)));
        pass(&mut book, 0.1);
        assert_eq!(TIDAL.map(|tidal| book.may_ask(SONG, tidal)), [false, true, false, false]);
    }

    #[test]
    fn the_two_seconds_begin_when_the_song_first_plays() {
        let mut book = Book::default();
        book.follow(Some(SONG));
        pass(&mut book, 100.0);
        assert!(!book.may_ask(SONG, Tidal::Nothing));
        book.note_playing(SONG);
        pass(&mut book, 1.9);
        assert!(!book.may_ask(SONG, Tidal::Nothing));
        book.note_playing(SONG);
        pass(&mut book, 0.1);
        assert!(book.may_ask(SONG, Tidal::Nothing));
    }

    /// Asks whenever that is allowed, in steps of 100 ms, and gives the times in seconds.
    fn ask_for_an_hour(answer: impl Fn(usize) -> Option<Answer>) -> Vec<f64> {
        let mut book = ready();
        let mut times = Vec::new();
        for step in 0..36_000 {
            if book.may_ask(SONG, Tidal::Lines) {
                book.note_asked(SONG);
                times.push(f64::from(step) / 10.0);
                if let Some(answer) = answer(times.len()) {
                    book.answered(SONG, answer);
                }
            }
            pass(&mut book, 0.1);
        }
        times
    }

    #[test]
    fn a_song_is_not_asked_about_too_often() {
        assert_eq!(ask_for_an_hour(|_| Some(Answer::Missing)), [0.0]);
        assert_eq!(ask_for_an_hour(|_| Some(with_lines())), [0.0]);
        let failing = ask_for_an_hour(|_| Some(Answer::Failed));
        assert_eq!(failing.len(), 4, "{failing:?}");
        assert!(failing.windows(2).all(|pair| (60.0..60.3).contains(&(pair[1] - pair[0]))), "{failing:?}");
        let silent = ask_for_an_hour(|_| None);
        assert_eq!(silent.len(), 4, "{silent:?}");
        assert!(silent.windows(2).all(|pair| (150.0..150.5).contains(&(pair[1] - pair[0]))), "{silent:?}");
        let waiting = ask_for_an_hour(|time| Some(if time == 1 { Answer::Wait(Duration::from_secs(600)) } else { Answer::Missing }));
        assert!(waiting.len() == 2 && (600.0..600.3).contains(&waiting[1]), "{waiting:?}");
    }

    #[test]
    fn a_missing_song_is_asked_about_again_after_six_hours() {
        let mut book = asked();
        book.answered(SONG, Answer::Missing);
        assert!(!book.wants_onsets(SONG));
        pass(&mut book, 6.0 * 3600.0 - 1.0);
        assert!(!book.may_ask(SONG, Tidal::Nothing) && !book.wants_onsets(SONG));
        pass(&mut book, 1.0);
        assert!(book.may_ask(SONG, Tidal::Nothing) && book.wants_onsets(SONG));
        assert!(!book.may_ask(SONG, Tidal::Lines), "the curve is gone");
    }

    #[test]
    fn a_withdrawn_request_is_no_failure_and_is_not_sent_again_at_once() {
        let mut book = asked();
        for _ in 0..10 {
            assert_eq!(book.waits_for(), Some(SONG));
            book.note_withdrawn();
            assert_eq!(book.waits_for(), None);
            assert_eq!(book.choose(SONG, Tidal::Lines), Shown::Tidal);
            pass(&mut book, 9.9);
            assert!(!book.may_ask(SONG, Tidal::Lines));
            pass(&mut book, 0.1);
            assert!(book.may_ask(SONG, Tidal::Lines));
            book.note_asked(SONG);
        }
    }

    #[test]
    fn a_song_change_leaves_the_request_and_what_came_of_it() {
        let mut book = asked();
        book.follow(Some(8));
        assert_eq!(book.waits_for(), Some(SONG));
        book.note_playing(8);
        book.put_curve(8, curve());
        assert!(book.may_ask(8, Tidal::Lines), "it has not been asked about");
        book.follow(Some(SONG));
        book.note_playing(SONG);
        pass(&mut book, 9.0);
        assert!(!book.may_ask(SONG, Tidal::Lines));
        pass(&mut book, 1.0);
        assert!(book.may_ask(SONG, Tidal::Lines), "a newer request may have taken its place");

        let mut book = asked();
        book.follow(Some(8));
        book.answered(SONG, with_words(true));
        assert_eq!(book.waits_for(), None);
        book.follow(Some(SONG));
        assert_eq!(book.choose(SONG, Tidal::NotYet), Shown::Words);

        // the answer for the song before, while the next one is asked about
        let mut book = asked();
        book.follow(Some(8));
        book.note_asked(8);
        book.answered(SONG, Answer::Missing);
        assert_eq!(book.waits_for(), Some(8));
    }

    #[test]
    fn a_curve_is_kept_until_the_outcome_is_known() {
        type Outcome = (&'static str, fn() -> Answer, bool);
        let outcomes: [Outcome; 6] = [
            ("words accepted", || with_words(true), false),
            ("words refused", || with_words(false), false),
            ("no words", with_lines, false),
            ("not found", || Answer::Missing, false),
            ("a failure", || Answer::Failed, true),
            ("a wait", || Answer::Wait(Duration::from_secs(1)), true),
        ];
        for (what, answer, is_kept) in outcomes {
            let mut book = begun();
            assert!(book.wants_onsets(SONG), "{what}");
            book.put_curve(SONG, curve());
            assert!(!book.wants_onsets(SONG), "{what}: it is there");
            book.answered(SONG, answer());
            assert_eq!(book.curves.contains_key(&SONG), is_kept, "{what}");
            assert!(!book.wants_onsets(SONG), "{what}");
            if !is_kept {
                book.put_curve(SONG, curve());
                assert!(!book.curves.contains_key(&SONG), "{what}: it came too late");
            }
        }
        let mut book = Book::default();
        for song in 1..=20 {
            book.follow(Some(song));
            book.put_curve(song, curve());
        }
        assert_eq!(book.curves.len(), 8);
        assert!(book.curves.contains_key(&20));
    }

    #[test]
    fn of_65_answers_the_least_used_goes() {
        let mut book = Book::default();
        for song in 1..=65 {
            book.follow(Some(song));
            book.put_curve(song, curve());
            book.answered(song, with_words(true));
            assert!(book.lyrics(1, Shown::Words).is_some(), "it is read all the time");
        }
        assert_eq!(book.answers.len(), 64);
        let gone: Vec<u64> = (1..=65).filter(|song| book.lyrics(*song, Shown::Words).is_none()).collect();
        assert_eq!(gone, [2]);
        assert_eq!(book.choose(2, Tidal::Lines), Shown::Tidal);
        assert!(book.wants_onsets(2), "otherwise it would never have words again");
    }

    #[test]
    fn at_most_512_verdicts_are_kept() {
        let mut book = Book::default();
        for song in 1..=600 {
            book.follow(Some(song));
            book.put_curve(song, curve());
            book.answered(song, with_words(false));
        }
        assert_eq!(book.verdicts.len(), 512);
    }

    #[test]
    fn nothing_is_left_of_the_lyrics_once_it_is_cleared() {
        let mut book = asked();
        book.answered(SONG, with_words(true));
        book.put_curve(8, curve());
        book.clear();
        assert!(book.lyrics(SONG, Shown::Words).is_none() && book.wants_onsets(SONG) && book.wants_onsets(8));
        assert_eq!(book.choose(SONG, Tidal::Lines), Shown::Tidal);
        book.put_curve(SONG, curve());
        assert!(!book.may_ask(SONG, Tidal::Lines), "it was asked about just now");
        pass(&mut book, 10.0);
        assert!(book.may_ask(SONG, Tidal::Lines));

        let mut book = asked();
        book.answered(SONG, Answer::Wait(Duration::from_secs(600)));
        book.clear();
        book.put_curve(SONG, curve());
        pass(&mut book, 599.0);
        assert!(!book.may_ask(SONG, Tidal::Lines), "LRCLIB still wants to be left alone");

        let mut book = asked();
        book.clear();
        assert_eq!(book.waits_for(), Some(SONG), "it still has to be withdrawn");
    }
}
