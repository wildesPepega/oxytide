//! What the app does when TIDAL lets another device of the account play (see `streaming_right`): the music stops here
//! with its place kept, and only the user takes it back. What plays from disk needs nobody's leave.

use std::time::{Duration, Instant};

use super::App;
use crate::audio::AudioCmd;
use crate::net::{Cmd, Purpose};

/// Whatever is refused so soon after a claim says nothing: the claim may still be on its way.
const CLAIM_SETTLES: Duration = Duration::from_secs(10);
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

fn plays_on(device: Option<&str>) -> String {
    format!("Playing on {} now", device.unwrap_or("another device"))
}

impl App {
    fn is_streaming(&self) -> bool {
        self.current.as_ref().is_some_and(|song| !self.from_disk.contains(&song.id))
    }

    pub(super) fn note_claim(&mut self) {
        self.is_elsewhere = false;
        self.claimed_at = Some(Instant::now());
    }

    /// The user goes on with the current song, which needs no new stream.
    pub(super) fn claim(&mut self) {
        if !self.offline && self.is_streaming() {
            self.note_claim();
            self.net.send(Cmd::Claim);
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
        self.is_elsewhere = true;
        self.claimed_at = None;
        // the engine would go on to it by itself
        if self.preload.take_if(|(_, _, id)| !self.from_disk.contains(id)).is_some() {
            self.audio.send(AudioCmd::ClearPreload);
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
            self.audio.send(AudioCmd::Pause);
        }
        if was_playing {
            self.toast(plays_on(device));
        }
    }

    pub(super) fn no_right(&mut self, track_id: u64, purpose: Purpose) {
        if let Purpose::Song { by_hand } = purpose {
            if self.loading == Some(track_id) {
                self.song_denied(by_hand);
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
