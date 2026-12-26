//! Notices when a song that should be playing makes no sound because its data is missing.

use std::time::{Duration, Instant};

/// A song that takes no longer than this to load is not worth a message.
const PATIENCE: Duration = Duration::from_secs(3);
/// Sound that comes and goes must not make the message flicker.
const STEADY: Duration = Duration::from_secs(1);
/// The engine says five times a second where the song is.
const GAP: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct Silence {
    position: f64,
    has_moved: bool,
    heard_at: Option<Instant>,
    sounds_since: Option<Instant>,
    is_told: bool,
}

impl Silence {
    pub fn begins_at(&mut self, position: f64) {
        self.position = position;
    }

    pub fn plays_at(&mut self, position: f64) {
        self.has_moved |= position != self.position;
        self.position = position;
    }

    /// Whether the silence is to be told. `is_starved`: the engine lacks data.
    pub fn look(&mut self, now: Instant, plays: bool, is_starved: bool) -> bool {
        if !plays {
            *self = Self { position: self.position, ..Self::default() };
            return false;
        }
        let has_moved = std::mem::take(&mut self.has_moved);
        if has_moved {
            self.sounds_since.get_or_insert(now);
        }
        if has_moved || !is_starved && !self.is_told {
            self.heard_at = Some(now);
        }
        let heard_at = *self.heard_at.get_or_insert(now);
        let silent = now.saturating_duration_since(heard_at);
        if silent > GAP {
            self.sounds_since = None;
        }
        self.is_told = if self.is_told {
            self.sounds_since.is_none_or(|since| heard_at.saturating_duration_since(since) < STEADY)
        } else {
            silent >= PATIENCE
        };
        self.is_told
    }

    #[cfg(test)]
    pub fn rewind(&mut self, by: Duration) {
        for at in [&mut self.heard_at, &mut self.sounds_since].into_iter().flatten() {
            *at = at.checked_sub(by).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEVER: [u32; 0] = [];

    /// Looks every 100 ms at what `plan` says of that moment: it plays, it lacks data, there is sound.
    /// Gives the times (in tenths of a second) at which the message comes and goes.
    fn changes(tenths: u32, plan: impl Fn(u32) -> (bool, bool, bool)) -> Vec<u32> {
        let (mut silence, start, mut position, mut was_told) = (Silence::default(), Instant::now(), 0.0, false);
        (0..tenths)
            .filter(|tenth| {
                let (plays, is_starved, has_sound) = plan(*tenth);
                if has_sound {
                    position += 0.1;
                }
                if plays {
                    silence.plays_at(position);
                }
                let is_told = silence.look(start + Duration::from_millis(100) * *tenth, plays, is_starved);
                std::mem::replace(&mut was_told, is_told) != is_told
            })
            .collect()
    }

    #[test]
    fn three_seconds_without_sound_are_told_until_it_is_back_for_one() {
        assert_eq!(changes(200, |t| (true, t >= 50, !(50..120).contains(&t))), [79, 130]);
    }

    #[test]
    fn a_short_silence_is_not_told() {
        assert_eq!(changes(200, |t| (true, t >= 50, !(50..78).contains(&t))), NEVER);
    }

    #[test]
    fn silence_that_lacks_no_data_is_not_told() {
        assert_eq!(changes(200, |t| (true, false, t < 50)), NEVER, "the end of a song");
        assert_eq!(changes(200, |t| (true, t >= 100, t < 50)), [129], "from when the data is missing");
    }

    #[test]
    fn a_pause_is_not_told_and_ends_the_message() {
        assert_eq!(changes(200, |t| (t < 50, true, t < 50)), NEVER);
        assert_eq!(changes(200, |t| (t < 100, true, t < 50)), [79, 100]);
        assert_eq!(changes(200, |t| (!(70..100).contains(&t), true, t < 50)), [130], "the time before the pause does not count");
    }

    #[test]
    fn sound_that_comes_and_goes_does_not_make_the_message_flicker() {
        assert_eq!(changes(300, |t| (true, t >= 50, t < 50 || t >= 100 && t % 15 < 8)), [79]);
        assert_eq!(changes(300, |t| (true, t >= 50, t < 50 || t >= 100 && t % 15 < 8 || t >= 200)), [79, 205]);
    }
}
