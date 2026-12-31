//! What the app does when TIDAL lets another device of the account play (see `streaming_right`): the music stops here
//! with its place kept, and only the user takes it back. What plays from disk needs nobody's leave.

use std::time::{Duration, Instant};

use super::App;
use crate::audio::AudioCmd;
use crate::config::RepeatMode;
use crate::net::{Cmd, Purpose};

/// Whatever is refused so soon after a claim says nothing: the claim may still be on its way.
const CLAIM_SETTLES: Duration = Duration::from_secs(10);
/// A notice that is read so soon after a claim was sent before it.
const CROSSED: Duration = Duration::from_secs(1);
/// Downloads try again now and then: nobody tells when the other device is done.
const DOWNLOADS_REST: Duration = Duration::from_secs(300);
const NOT_HANDED_OVER: &str = "TIDAL still plays on another device, so it can't play here. Pause it there, then press Play again.";

/// Who starts a song. Only a hand takes the right to stream from another device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum By {
    Hand,
    /// As when a song follows on another, or is loaded again after a break.
    Itself,
}

/// What a pause means for a song that comes up by itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Pause {
    /// It waits for Play.
    Holds,
    /// The pause was for another device: the song is asked for, and plays if TIDAL allows it.
    Yields,
}

fn plays_on(device: Option<&str>) -> String {
    format!("Playing on {} now", device.unwrap_or("another device"))
}

impl App {
    fn is_streaming(&self) -> bool {
        self.current.as_ref().is_some_and(|song| !self.from_disk.contains(&song.id))
    }

    /// Whether a song that comes from TIDAL is still to come in the queue. The radio behind it does not count: it goes
    /// on by itself, and saved songs are not to take the music from another device for that.
    fn is_stream_ahead(&self) -> bool {
        let ahead = match self.repeat_mode() {
            _ if self.offline => return false,
            RepeatMode::One => return false,
            RepeatMode::All => (0..self.queue.len()).collect(),
            RepeatMode::Off => self.upcoming(),
        };
        ahead.into_iter().any(|index| self.queue.get(index).is_some_and(|song| !self.downloads.playable(song.id)))
    }

    /// The user has started music here.
    pub(super) fn claim(&mut self) {
        self.is_elsewhere = false;
        self.claimed_at = Some(Instant::now());
        self.net.send(Cmd::Claim);
    }

    /// The user has started a song that is there already, on disk or in the engine.
    pub(super) fn claim_if_streamed(&mut self) {
        if self.is_streaming() || self.is_stream_ahead() {
            self.claim();
        } else {
            self.net.send(Cmd::DropClaim);
        }
    }

    /// The engine gets a song. If its stream comes from TIDAL, nothing keeps this device from others.
    pub(super) fn note_source(&mut self, track_id: u64, is_from_disk: bool) {
        if is_from_disk {
            self.from_disk.insert(track_id);
        } else {
            self.from_disk.remove(&track_id);
            self.is_elsewhere = false;
            self.downloads_rest = None;
        }
    }

    pub(super) fn taken_over(&mut self, device: Option<&str>) {
        if self.claimed_at.is_some_and(|at| at.elapsed() < CROSSED) {
            return;
        }
        self.is_elsewhere = true;
        self.claimed_at = None;
        // the engine would go on to it by itself
        if self.preload.take_if(|(_, _, id)| !self.from_disk.contains(id)).is_some() {
            self.audio.send(AudioCmd::ClearPreload);
            self.mixing.unqueued();
        }
        if !self.is_streaming() {
            return;
        }
        let was_playing = self.playing && !self.finished;
        if self.in_jam() {
            // also while the room is paused: somebody else in it may go on
            self.jam_goes_silent();
        } else if was_playing && self.loading.is_some() {
            (self.autoplay, self.playing) = (false, false);
        } else if was_playing {
            self.pause.get_or_insert(Pause::Yields);
            self.audio.send(AudioCmd::Pause);
        }
        if was_playing {
            self.toast(plays_on(device));
        }
    }

    pub(super) fn no_right(&mut self, track_id: u64, purpose: Purpose) {
        if let Purpose::Song { request } = purpose {
            let (latest, by) = self.asked;
            if self.loading == Some(track_id) && request == latest {
                self.song_denied(by == By::Hand);
            }
            return;
        }
        let is_settling = self.claimed_at.is_some_and(|at| at.elapsed() < CLAIM_SETTLES);
        self.is_elsewhere |= !is_settling;
        match purpose {
            Purpose::Song { .. } | Purpose::Prepare => {}
            Purpose::Preload => self.preload_failed(track_id),
            Purpose::Waveform => self.waveforms.not_allowed(track_id),
            Purpose::Download => {
                self.downloads.put_back(track_id);
                if self.downloads_rest.replace(Instant::now() + DOWNLOADS_REST).is_none() {
                    self.toast("Downloads wait: TIDAL is playing on another device".into());
                }
            }
        }
    }

    /// The song waits for play at its place, whichever song that is: the next one would not be given either.
    fn song_denied(&mut self, by_hand: bool) {
        let was_known = std::mem::replace(&mut self.is_elsewhere, true);
        self.claimed_at = None;
        let was_to_play = self.playing;
        if self.in_jam() {
            self.jam_goes_silent();
            // the room goes from song to song without it
            if was_known && !by_hand {
                return;
            }
        } else {
            self.broken = None;
            self.audio.send(AudioCmd::Halt);
            self.wait_for_play(self.position);
        }
        if was_to_play {
            self.toast(if by_hand { NOT_HANDED_OVER.into() } else { plays_on(None) });
        }
    }
}
