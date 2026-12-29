//! What the editor of transitions has the app do: play one, keep it, and put a first beat right.

use super::mix_view::{EditorAsk, MixEditor};
use super::App;
use crate::audio::{Audition, AudioCmd, Heard, Loudness};
use crate::envelope::LONGEST;
use crate::model::{StreamInfo, Track};
use crate::net::Cmd;
use crate::transition::edit::{Deck, Draft};
use crate::transition::own::{FirstBeat, Length, Mixes, Own};
use crate::transition::Mix;

const IN_A_JAM: &str = "Not during a jam.";
const OFFLINE: &str = "Offline: both songs have to be saved for this.";
const ELSEWHERE: &str = "Another device is playing with this account.";
const NOT_LOADED: &str = "This song could not be loaded.";
const BUSY: &str = "Could not ask TIDAL for the songs. Please try again.";
const NOT_KEPT: &str = "Transitions cannot be kept: mixes.json cannot be read.";
const NOT_WRITTEN: &str = "Your transitions could not be saved. Oxytide tries again with your next change and when it closes.";
const TRANSITION_REFUSED: &str = "This transition cannot be kept.";
const FIRST_BEAT_REFUSED: &str = "This first beat cannot be kept.";

/// A transition that is played before it is due.
pub(super) struct Listening {
    songs: [Track; 2],
    mix: Mix,
    stage: Stage,
}

enum Stage {
    /// With the streams that are there.
    Asked(Box<[Option<StreamInfo>; 2]>),
    Sounds,
    /// The engine was told to stop and has not said yet that it did. Until then it must not get another one.
    Ends { is_wanted_again: bool },
}

impl App {
    pub(super) fn answer_mix_editor(&mut self, ask: EditorAsk) {
        #[cfg(test)]
        if let Some(editor) = &mut self.mix_editor {
            editor.asked.push(ask);
        }
        match ask {
            EditorAsk::Listen => self.listen(),
            EditorAsk::Stop => self.end_listening(),
            EditorAsk::Automatic => self.back_to_automatic(),
            EditorAsk::FirstBeat(deck) => self.move_first_beat(deck),
            EditorAsk::Closed => self.close_mix_editor(),
        }
    }

    /// Every way out of the editor comes through here.
    pub(super) fn close_mix_editor(&mut self) {
        let Some(editor) = self.mix_editor.take() else { return };
        self.end_listening();
        self.keep_transition(&editor);
    }

    /// The list is gone, and there is nothing to keep the transition for.
    pub(super) fn forget_transitions_of(&mut self, list: &str) {
        if self.mix_editor.take_if(|editor| editor.list == list).is_some() {
            self.end_listening();
        }
        let mixes = self.mixing.mixes();
        mixes.forget_list(list);
        mixes.write();
    }

    pub(super) fn tell_if_not_kept(&mut self) {
        #[cfg(debug_assertions)]
        if crate::demo::enabled() {
            return;
        }
        if !self.mixing.mixes().is_kept() {
            self.toast(NOT_KEPT.into());
        }
    }

    /// Once in each tick.
    pub(super) fn tell_if_not_written(&mut self) {
        if self.mixing.mixes.as_ref().is_some_and(Mixes::has_new_trouble) {
            self.toast(NOT_WRITTEN.into());
        }
    }

    fn keep_transition(&mut self, editor: &MixEditor) {
        // without both shapes nothing can have been changed
        let Some((draft, [old_seconds, new_seconds])) = editor.draft().zip(editor.seconds()) else { return };
        let (list, old, new) = (editor.list.as_str(), editor.old.id, editor.new.id);
        let mixes = self.mixing.mixes();
        let before = mixes.get(list, old, new).filter(|own| own.fits(Length::Measured(old_seconds), Length::Measured(new_seconds))).map(Draft::from);
        let is_taken = if before == Some(draft) {
            true
        } else if draft.is_auto {
            // one for other lengths has not been seen here, so it stays
            before.is_none() || mixes.remove(list, old, new)
        } else {
            mixes.put(Own { list: list.into(), old, new, old_seconds, new_seconds, bars: draft.bars, has_own_curves: draft.has_own_curves, mix: draft.mix })
        };
        mixes.write();
        if !is_taken {
            self.toast(TRANSITION_REFUSED.into());
        }
    }

    fn back_to_automatic(&mut self) {
        let Some(editor) = &mut self.mix_editor else { return };
        editor.go_automatic();
        let mixes = self.mixing.mixes();
        mixes.remove(&editor.list, editor.old.id, editor.new.id);
        mixes.write();
    }

    fn move_first_beat(&mut self, deck: Deck) {
        let Some((editor, grid)) = self.mix_editor.as_ref().and_then(|editor| Some((editor, editor.grid(deck)?))) else { return };
        let song = if deck == Deck::Old { editor.old.id } else { editor.new.id };
        let mixes = self.mixing.mixes();
        let is_taken = mixes.set_first_beat(FirstBeat { song, first: grid.first + grid.beat, beat: grid.beat });
        mixes.write();
        if !is_taken {
            self.toast(FIRST_BEAT_REFUSED.into());
        }
        if let Some(mut editor) = self.mix_editor.take() {
            self.learn_pair(&mut editor);
            self.mix_editor = Some(editor);
        }
    }

    /// Why the transition between these songs cannot be played now.
    pub(super) fn why_silent(&self, songs: [&Track; 2]) -> Option<&'static str> {
        let is_missing = || songs.iter().any(|song| self.downloads.local(song.id).is_none());
        if self.in_jam() {
            Some(IN_A_JAM)
        } else if self.offline && is_missing() {
            Some(OFFLINE)
        } else if self.is_elsewhere && is_missing() {
            Some(ELSEWHERE)
        } else {
            None
        }
    }

    /// The user wants to hear a transition, and nothing has come in between.
    pub(super) fn is_listening(&self) -> bool {
        self.listening.as_ref().is_some_and(|listening| !matches!(listening.stage, Stage::Ends { is_wanted_again: false }))
    }

    /// The engine was told to put the song aside, paused. Reports that it plays are from before.
    pub(super) fn is_song_aside(&self) -> bool {
        matches!(&self.listening, Some(Listening { stage: Stage::Sounds | Stage::Ends { .. }, .. }))
    }

    /// Why the shape of a song does not come.
    pub(super) fn why_unknown(&self, song: &Track) -> Option<&'static str> {
        if self.mixing.shape(song.id).is_some() {
            return None;
        }
        let is_saved = self.downloads.is_saved(song.id);
        let is_loadable = song.duration > 0 && f64::from(song.duration) <= LONGEST;
        if !is_loadable || self.mixing.is_without(song.id) || self.waveforms.gives_up(song.id, is_saved) || self.offline && !is_saved {
            Some(NOT_LOADED)
        } else if self.is_elsewhere && !is_saved {
            Some(ELSEWHERE)
        } else {
            None
        }
    }

    fn listen(&mut self) {
        let Some((editor, draft)) = self.mix_editor.as_ref().and_then(|editor| Some((editor, editor.draft()?))) else { return };
        let songs = [editor.old.clone(), editor.new.clone()];
        let why_alone = editor.left_alone().map(|alone| alone.why);
        if let Some(why) = why_alone.or_else(|| self.why_silent(songs.each_ref())) {
            self.toast(why.into());
            return;
        }
        match &mut self.listening {
            Some(Listening { stage: Stage::Ends { is_wanted_again }, .. }) => *is_wanted_again = true,
            Some(_) => return,
            None => {
                let streams = songs.each_ref().map(|song| self.downloads.local(song.id));
                for (song, _) in songs.iter().zip(&streams).filter(|(_, stream)| stream.is_none()) {
                    if !self.net.send(Cmd::ResolveAudition { track_id: song.id }) {
                        self.toast(BUSY.into());
                        return;
                    }
                }
                // a song on its way would take the sound away again
                self.autoplay = false;
                if self.loading.is_some() {
                    self.playing = false;
                    self.net.send(Cmd::DropClaim);
                }
                self.listening = Some(Listening { songs, mix: draft.mix, stage: Stage::Asked(streams.into()) });
            }
        }
        self.show_listening(Some((None, None)));
    }

    fn show_listening(&mut self, at: Option<(Option<f64>, Option<f64>)>) {
        if let Some(editor) = &mut self.mix_editor {
            editor.set_listening(at);
        }
    }

    pub(super) fn end_listening(&mut self) {
        let Some(listening) = &mut self.listening else { return };
        match listening.stage {
            Stage::Asked(_) => self.listening = None,
            Stage::Sounds => {
                self.audio.send(AudioCmd::EndAudition);
                listening.stage = Stage::Ends { is_wanted_again: false };
            }
            Stage::Ends { .. } => listening.stage = Stage::Ends { is_wanted_again: false },
        }
        self.show_listening(None);
    }

    /// Once in each tick: what is heard is always what the editor shows.
    pub(super) fn go_on_listening(&mut self) {
        let Some(listening) = &self.listening else { return };
        let is_taken = self.is_elsewhere && self.why_silent(listening.songs.each_ref()) == Some(ELSEWHERE);
        let is_jam = self.jam.is_some();
        let shown = self.mix_editor.as_ref().filter(|editor| editor.left_alone().is_none()).and_then(MixEditor::draft).map(|draft| draft.mix);
        let Some(listening) = &mut self.listening else { return };
        match &mut listening.stage {
            Stage::Ends { .. } => {}
            _ if is_jam || shown != Some(listening.mix) => self.end_listening(),
            _ if is_taken => {
                self.end_listening();
                self.toast(ELSEWHERE.into());
            }
            Stage::Asked(streams) if self.loading.is_none() => {
                let [Some(old), Some(new)] = &mut **streams else { return };
                let [old, new] = [(old, &listening.songs[0]), (new, &listening.songs[1])].map(|(info, song)| {
                    let info = std::mem::take(info);
                    let loudness = Loudness::from_stream(&info);
                    Heard { source: info.source, codec: info.codec, track: Box::new(song.clone()), quality: info.audio_quality.unwrap_or_default(), loudness }
                });
                self.audio.send(AudioCmd::Audition { old, new, mix: listening.mix });
                listening.stage = Stage::Sounds;
                (self.autoplay, self.playing) = (false, false);
                self.net.send(Cmd::DropClaim);
                self.mixing.sought();
            }
            _ => {}
        }
    }

    pub(super) fn audition_stream(&mut self, track_id: u64, info: StreamInfo) {
        let Some(Listening { songs, stage: Stage::Asked(streams), .. }) = &mut self.listening else { return };
        if let Some(index) = songs.iter().position(|song| song.id == track_id) {
            streams[index] = Some(info);
        }
    }

    pub(super) fn audition_failed(&mut self, track_id: u64, message: &str, is_elsewhere: bool) {
        let is_awaited = matches!(&self.listening, Some(Listening { songs, stage: Stage::Asked(_), .. }) if songs.iter().any(|song| song.id == track_id));
        if is_awaited {
            self.end_listening();
            self.toast(if is_elsewhere { ELSEWHERE.into() } else { format!("The transition could not be played: {message}") });
        }
    }

    pub(super) fn audition_says(&mut self, said: Audition) {
        match (said, self.listening.as_ref().map(|listening| &listening.stage)) {
            (Audition::At { old, new }, Some(Stage::Sounds)) => self.show_listening(Some((old, new))),
            (Audition::Over { message }, Some(&(Stage::Sounds | Stage::Ends { .. }))) => {
                let Some(Listening { songs, stage, .. }) = self.listening.take() else { return };
                self.show_listening(None);
                self.mixing.sought();
                if let Some(message) = message {
                    // the address may be the reason
                    songs.iter().for_each(|song| self.net.forget_stream(song.id));
                    self.toast(message);
                }
                if matches!(stage, Stage::Ends { is_wanted_again: true }) {
                    self.listen();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
