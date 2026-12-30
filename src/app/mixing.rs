//! With `TransitionMode::Mix`: which transition the next song gets, and what has to be known for it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::Id;

use crate::app::{App, LIKED_UUID};
use crate::audio::AudioCmd;
use crate::beat::{Shape, Shapes};
use crate::config::StreamQuality;
use crate::model::{CreditGroup, Lyrics, Track};
use crate::net::Cmd;
use crate::transition::edit::with_first;
use crate::transition::own::{Length, Mixes, Own};
use crate::transition::{as_planned, key_of, mix, plan, sung, Follow, Mix, Side, Transition, TransitionMode};

/// Seconds of a song below which the choice has too little to go by.
const LEAST: f64 = 60.0;
/// A transition stands from so many seconds before it on: another one takes a new decoder, and maybe a new request.
const NOTICE: f64 = 10.0;
/// How long a transition waits for the lyrics of its songs.
const LYRICS_WAIT: Duration = Duration::from_secs(5);
/// Songs whose lyrics are remembered. Two are needed.
const LYRICS: usize = 8;

#[derive(Default)]
pub struct Mixing {
    /// Read when Mix is first on or a transition is edited, as `mixes`.
    shapes: Option<Shapes>,
    /// The user's own transitions and corrected first beats.
    pub(super) mixes: Option<Mixes>,
    /// For the page of a list, and the numbers and the list that it was made for.
    notes: Option<((u64, u64, String), Arc<ListNotes>)>,
    /// Songs that were analysed in vain.
    without: HashSet<u64>,
    /// What TIDAL was asked about songs, for the choice or for the page. The newest last.
    asked: Vec<Asked>,
    /// Raised when `shapes` or `asked` have something new.
    news: u64,
    /// What the transition was worked out from last, and that transition.
    chosen: Option<(Basis, Choice)>,
    /// The next song that the engine has, and the transition it was told.
    told: Option<(u64, Follow)>,
    /// The same for the song before that one. The engine may have begun with it before it heard of the other one.
    replaced: Option<(u64, Follow)>,
    /// A seek may have taken the transition from the engine.
    is_unsure: bool,
    /// The song that sounds under the current one, and how it came in.
    entered: Option<(u64, Mix)>,
    /// How the current song came in, as long as it can still run at another tempo.
    came_in: Option<Mix>,
}

/// What the rows of a mixed list show beside the songs.
#[derive(Default)]
pub(super) struct ListNotes {
    /// The user's own transitions by their songs, the old one first.
    pub own: HashMap<(u64, u64), Own>,
    /// Beats a minute, as far as they were measured.
    pub tempos: HashMap<u64, f64>,
}

/// Why Oxytide makes no transition between two songs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Unmixed {
    Album,
    Short,
}

impl Unmixed {
    /// The rule for what is played and for what the editor shows.
    fn of(old: &Track, new: &Track, shapes: [Option<&Shape>; 2]) -> Option<Self> {
        if follows_on_album(old, new) {
            Some(Self::Album)
        } else if shapes.into_iter().flatten().any(|shape| shape.seconds < LEAST) {
            Some(Self::Short)
        } else {
            None
        }
    }

    fn follow(self) -> Follow {
        match self {
            Self::Album => Follow::Gapless,
            Self::Short => Follow::AsSet,
        }
    }
}

/// What two songs get that Oxytide makes no transition for.
#[derive(Clone, Copy)]
pub(super) struct LeftAlone {
    pub why: &'static str,
    /// What is heard, in the form of a mix.
    pub heard: Mix,
}

#[derive(Clone, Copy)]
struct Choice {
    follow: Follow,
    /// Made by the user, so nothing else has a say in it.
    is_own: bool,
}

impl From<Follow> for Choice {
    fn from(follow: Follow) -> Self {
        Self { follow, is_own: false }
    }
}

/// One request brings the lyrics of a song and then its credits.
#[derive(Clone)]
struct Asked {
    song: u64,
    at: Instant,
    lyrics: Answer<Lyrics>,
    credits: Answer<Vec<CreditGroup>>,
    /// The page relies on a request of the choice that was still open.
    is_shared: bool,
}

#[derive(Clone)]
enum Answer<T> {
    Awaited,
    Failed,
    Is(T),
}

impl<T> Answer<T> {
    /// `None`: a request failed, which takes the place of nothing that is known.
    fn arrived(&mut self, answer: Option<T>) {
        match answer {
            Some(answer) => *self = Self::Is(answer),
            None if matches!(self, Self::Is(_)) => {}
            None => *self = Self::Failed,
        }
    }

    fn known(self) -> Option<T> {
        if let Self::Is(answer) = self { Some(answer) } else { None }
    }
}

impl Asked {
    fn has_failed(&self) -> bool {
        matches!(self.lyrics, Answer::Failed) || matches!(self.credits, Answer::Failed)
    }
}

/// All that a transition depends on.
#[derive(Clone, Copy, PartialEq)]
struct Basis {
    setting: Transition,
    current: Option<u64>,
    next: Option<(usize, u64)>,
    news: u64,
    lyrics_rev: u64,
    has_come_in: bool,
    /// Of the list that plays, for this account.
    list: Id,
    revision: u64,
}

impl Mixing {
    /// Reads what is on disk, if that has not happened yet.
    pub(super) fn load(&mut self) {
        if self.shapes.is_none() || self.mixes.is_none() {
            self.shapes.get_or_insert_with(Shapes::load);
            self.mixes.get_or_insert_with(Mixes::load);
            self.news += 1;
        }
    }

    pub(super) fn mixes(&mut self) -> &mut Mixes {
        self.load();
        self.mixes.get_or_insert_default()
    }

    fn revision(&self) -> u64 {
        self.mixes.as_ref().map_or(0, Mixes::revision)
    }

    /// `list` is a key of `mixes.json`.
    pub(super) fn notes(&mut self, list: &str) -> Arc<ListNotes> {
        self.load();
        let (news, revision) = (self.news, self.revision());
        if let Some((_, notes)) = self.notes.as_ref().filter(|((of_news, of_revision, of), _)| (*of_news, *of_revision) == (news, revision) && of == list) {
            return Arc::clone(notes);
        }
        let own = self.mixes.as_ref().map_or_default(|mixes| mixes.of_list(list).map(|own| ((own.old, own.new), own.clone())).collect());
        let tempos = self.shapes.as_ref().map_or_default(|shapes| shapes.tempos().collect());
        let notes = Arc::new(ListNotes { own, tempos });
        self.notes = Some(((news, revision, list.to_owned()), Arc::clone(&notes)));
        notes
    }

    /// Whether a transition of the user's own is played between its songs.
    pub(super) fn uses(&self, own: &Own, old: &Track, new: &Track) -> bool {
        let length = |song: &Track| {
            let measured = self.shapes.as_ref().and_then(|shapes| shapes.get(song.id));
            measured.map_or_else(|| Length::Told(song.duration.into()), |shape| Length::Measured(shape.seconds))
        };
        own.fits(length(old), length(new))
    }

    /// The song was analysed in vain.
    pub(super) fn is_without(&self, song: u64) -> bool {
        self.without.contains(&song)
    }

    pub fn shape_arrived(&mut self, song: u64, shape: Option<Shape>) {
        let shapes = self.shapes.get_or_insert_with(Shapes::load);
        if let Some(shape) = shape {
            shapes.put(song, shape);
        }
        if shapes.get(song).is_none() {
            self.without.insert(song);
        }
        self.news += 1;
    }

    /// With the first beat that the user has set.
    pub fn shape(&self, song: u64) -> Option<Shape> {
        Some(self.corrected(song, self.shapes.as_ref()?.get(song)?))
    }

    pub(super) fn corrected(&self, song: u64, shape: Shape) -> Shape {
        let set = self.mixes.as_ref().and_then(|mixes| mixes.first_beat(song));
        set.map_or(shape, |set| with_first(shape, set.first, set.beat))
    }

    /// Another number when a shape or lyrics have come.
    pub fn news(&self) -> u64 {
        self.news
    }

    fn note_asked(&mut self, song: u64) {
        let mut asked = Asked { song, at: Instant::now(), lyrics: Answer::Awaited, credits: Answer::Awaited, is_shared: false };
        if let Some(index) = self.asked.iter().position(|asked| asked.song == song) {
            let before = self.asked.remove(index);
            // only one of the two may have failed
            asked.lyrics = before.lyrics.known().map_or(Answer::Awaited, Answer::Is);
            asked.credits = before.credits.known().map_or(Answer::Awaited, Answer::Is);
        }
        self.asked.push(asked);
        let surplus = self.asked.len().saturating_sub(LYRICS);
        self.asked.drain(..surplus);
    }

    /// Of any song. `None`: the request failed, and nothing is sung there.
    pub fn lyrics_arrived(&mut self, song: u64, lyrics: Option<&Lyrics>) {
        if let Some(asked) = self.asked.iter_mut().find(|asked| asked.song == song) {
            asked.lyrics.arrived(lyrics.cloned());
        }
        self.news += 1;
    }

    pub fn credits_arrived(&mut self, song: u64, groups: Option<&[CreditGroup]>) {
        if let Some(asked) = self.asked.iter_mut().find(|asked| asked.song == song) {
            asked.credits.arrived(groups.map(<[_]>::to_vec));
        }
    }

    pub fn speed(&self, place: f64) -> f64 {
        self.came_in.map_or(1.0, |mix| mix.tempo.at(mix.tempo.heard(place - mix.enter)))
    }

    /// The current song is at `place`. Whether it has just come back to its own tempo.
    pub fn has_settled(&mut self, place: f64) -> bool {
        self.is_at_own_tempo(place) && self.came_in.take().is_some()
    }

    #[allow(clippy::float_cmp, reason = "it is exactly 1 when the glide is over")]
    pub fn is_at_own_tempo(&self, place: f64) -> bool {
        self.speed(place) == 1.0
    }

    fn tell(&mut self, song: u64, follow: Follow) {
        if let Some(before) = self.told.filter(|(id, _)| *id != song) {
            self.replaced = Some(before);
        }
        (self.told, self.is_unsure) = (Some((song, follow)), false);
    }

    /// The engine begins anew at that place, at the song's own tempo. A jam does that too.
    pub fn sought(&mut self) {
        (self.entered, self.replaced, self.came_in, self.is_unsure) = (None, None, None, true);
    }

    /// The engine drops a mix that has begun, and one that a seek takes to less than a second before it, or past it.
    pub fn seeks(&mut self, to: f64) {
        let has_entered = self.entered.is_some();
        if let Some((_, follow)) = &mut self.told {
            if matches!(follow, Follow::Mix(mix) if has_entered || to + 1.0 >= mix.leave) {
                *follow = Follow::Gapless;
            }
        }
        self.sought();
    }

    /// The engine was told to forget the next song. `replaced` keeps it: the mixer may have begun with it.
    pub fn unqueued(&mut self) {
        self.replaced = self.told.take().or(self.replaced);
    }

    /// The current song gives way to one that has to be loaded.
    pub fn left(&mut self) {
        (self.entered, self.replaced, self.came_in, self.told) = (None, None, None, None);
    }

    /// A song is the current one now. How it came in, if it sounded before.
    pub fn started(&mut self, song: u64) -> Option<Mix> {
        let entered = self.entered.filter(|(id, _)| *id == song).map(|(_, mix)| mix);
        self.left();
        self.came_in = entered.filter(|mix| (mix.tempo.speed - 1.0).abs() > f64::EPSILON);
        entered
    }

    pub fn failed(&mut self, song: u64) {
        self.entered.take_if(|(id, _)| *id == song);
        self.told.take_if(|(id, _)| *id == song);
        self.replaced.take_if(|(id, _)| *id == song);
    }

    pub fn save(&mut self) {
        if let Some(shapes) = &mut self.shapes {
            shapes.save();
        }
        if let Some(mixes) = &mut self.mixes {
            mixes.save();
        }
    }

    /// Before the cache is cleared. The songs are analysed again.
    pub fn clear_shapes(&mut self) {
        if let Some(shapes) = &mut self.shapes {
            shapes.forget();
        }
        self.notes = None;
        self.without.clear();
    }

    pub fn forget(&mut self) {
        self.clear_shapes();
        // Transitions are not on TIDAL: they wait here for the account to come back.
        *self = Self { mixes: self.mixes.take(), ..Self::default() };
    }

    /// The next song and the transition into it. `place`: where the current song is.
    pub fn joint(&self, place: f64) -> Option<(u64, Mix)> {
        let told = || match self.told? {
            // after a seek the engine may have dropped the mix without a word: past its place the new song would sound
            (song, Follow::Mix(mix)) if !self.is_unsure || place <= mix.leave + 1.0 => Some((song, mix)),
            _ => None,
        };
        self.entered.or_else(told)
    }
}

impl App {
    /// The setting, or Mix if the list that plays asks for it.
    pub(super) fn transition(&self) -> Transition {
        let setting = self.cfg.transition();
        let is_mixed = self.playing_from.as_ref().is_some_and(|list| self.cfg.mixes(list));
        if is_mixed { Transition { mode: TransitionMode::Mix, ..setting } } else { setting }
    }

    /// Whether `list` asks for Mix. `None`: it has no say, because everything is mixed or it is no playlist.
    pub(super) fn asks_for_mix(&self, list: &str) -> Option<bool> {
        let is_playlist = !list.starts_with("album:") && !list.starts_with("artist:");
        (is_playlist && self.cfg.transition().mode != TransitionMode::Mix).then(|| self.cfg.mixes(list))
    }

    pub(super) fn set_mixes(&mut self, list: &str, is_on: bool) {
        self.cfg.set_mixes(list, is_on);
        self.tell_transition();
        self.touch();
    }

    pub(super) fn tell_transition(&mut self) {
        // songs of a jam follow each other without a gap: a crossfade would start them apart
        let wanted = if self.in_jam() { Transition { mode: TransitionMode::Off, seconds: self.cfg.crossfade_secs } } else { self.transition() };
        if wanted != self.told_transition {
            self.told_transition = wanted;
            self.audio.send(AudioCmd::SetTransition(wanted));
        }
    }

    /// The key of a list in `mixes.json`: its uuid. The liked songs of all accounts share one uuid.
    pub(super) fn list_key(&self, uuid: &str) -> String {
        if uuid == LIKED_UUID { format!("{LIKED_UUID}:{}", self.cfg.user_id.unwrap_or_default()) } else { uuid.to_owned() }
    }

    /// Whether the transitions between the songs of this list can be changed.
    pub(super) fn edits_transitions(&self, uuid: &str) -> bool {
        (uuid == LIKED_UUID || self.owns(uuid)) && self.is_mixed(uuid) && !self.in_jam()
    }

    /// Whether the songs of this playlist are mixed when it plays.
    pub(super) fn is_mixed(&self, uuid: &str) -> bool {
        let is_playlist = !uuid.starts_with("album:") && !uuid.starts_with("artist:");
        is_playlist && (self.cfg.transition().mode == TransitionMode::Mix || self.cfg.mixes(uuid))
    }

    /// What the user has made for these two songs in the list that plays.
    fn own_mix(&self, old: &Track, new: &Track) -> Option<Mix> {
        let list = self.list_key(self.playing_from.as_ref()?);
        let own = self.mixing.mixes.as_ref()?.get(&list, old.id, new.id)?;
        self.mixing.uses(own, old, new).then_some(own.mix)
    }

    /// `None`: Oxytide makes a transition for these songs in a mixed list.
    pub(super) fn left_alone(&self, old: &Track, new: &Track, shapes: &[Shape; 2]) -> Option<LeftAlone> {
        let unmixed = Unmixed::of(old, new, shapes.each_ref().map(Some))?;
        let mode = if unmixed.follow() == Follow::Gapless { TransitionMode::Off } else { TransitionMode::Mix };
        let plan = plan(Transition { mode, seconds: self.cfg.crossfade_secs }, shapes[0].seconds);
        let why = match unmixed {
            Unmixed::Album => "These songs follow each other on the album, so they play without a gap.",
            Unmixed::Short if plan.fade > 0.0 => "One of these songs is shorter than a minute, so they get the crossfade from the settings.",
            Unmixed::Short => "One of these songs is shorter than a minute, so they play without a gap.",
        };
        Some(LeftAlone { why, heard: as_planned(plan) })
    }

    fn follow(&self) -> Follow {
        self.choice().follow
    }

    fn choice(&self) -> Choice {
        if self.transition().mode != TransitionMode::Mix {
            return Follow::AsSet.into();
        }
        if self.in_jam() {
            return Follow::Gapless.into();
        }
        let next = self.preload.and_then(|(index, _, id)| self.queue.get(index).filter(|song| song.id == id));
        let Some((old, new)) = self.current.as_ref().zip(next) else { return Follow::AsSet.into() };
        if old.id == new.id {
            return Follow::Gapless.into();
        }
        if let Some(mix) = self.own_mix(old, new) {
            return Choice { follow: if self.has_its_tempo(&mix) { Follow::Mix(mix) } else { Follow::AsSet }, is_own: true };
        }
        let shapes = [old, new].map(|song| self.mixing.shape(song.id));
        if let Some(unmixed) = Unmixed::of(old, new, shapes.each_ref().map(Option::as_ref)) {
            return unmixed.follow().into();
        }
        let [Some(old_shape), Some(new_shape)] = &shapes else { return Follow::AsSet.into() };
        self.mixed((old, old_shape), (new, new_shape)).map_or(Follow::AsSet, Follow::Mix).into()
    }

    /// Whether the current song runs at its own tempo when `mix` begins. A transition counts on that.
    fn has_its_tempo(&self, mix: &Mix) -> bool {
        self.mixing.came_in.is_none_or(|came| mix.leave >= came.enter + came.tempo.passed(came.tempo.hold + came.tempo.glide))
    }

    fn mixed(&self, (old, old_shape): (&Track, &Shape), (new, new_shape): (&Track, &Shape)) -> Option<Mix> {
        let [old_sung, new_sung] = [old, new].map(|song| self.sung(song));
        let key = |song: &Track| key_of(song.key.as_deref(), song.key_scale.as_deref());
        let old = Side { shape: old_shape, key: key(old), sung: &old_sung };
        let new = Side { shape: new_shape, key: key(new), sung: &new_sung };
        Some(mix(old, new, self.cfg.crossfade_secs)).filter(|mix| self.has_its_tempo(mix))
    }

    /// From when to when somebody sings in `song`, as far as that is known.
    pub(super) fn sung(&self, song: &Track) -> Vec<(f64, f64)> {
        let shown = self.lyrics.as_ref().filter(|_| self.shown.as_ref().is_some_and(|(id, _)| *id == song.id));
        let of_tidal = || self.tidal_lyrics.as_ref().filter(|_| self.info_for == Some(song.id));
        let asked = || {
            let asked = self.mixing.asked.iter().find(|asked| asked.song == song.id)?;
            if let Answer::Is(lyrics) = &asked.lyrics { Some(lyrics) } else { None }
        };
        let lyrics = shown.or_else(of_tidal).or_else(asked);
        lyrics.map_or_default(|lyrics| sung(&crate::lyrics::build(lyrics, f64::from(song.duration))))
    }

    /// As [`Self::follow`], for a song that the engine gets now.
    pub(super) fn first_follow(&mut self, song: u64) -> Follow {
        let follow = match self.follow() {
            Follow::Mix(mix) if self.position + NOTICE > mix.leave => Follow::Gapless,
            follow => follow,
        };
        self.mixing.tell(song, follow);
        follow
    }

    /// The song has to be analysed, and nobody has tried.
    pub(super) fn lacks_shape(&self, song: u64) -> bool {
        // nobody would answer there
        #[cfg(debug_assertions)]
        if crate::demo::is_silent() {
            return false;
        }
        let is_unknown = |shapes: &Shapes| shapes.get(song).is_none() && !self.mixing.without.contains(&song);
        self.transition().mode == TransitionMode::Mix && !self.in_jam() && self.mixing.shapes.as_ref().is_some_and(is_unknown)
    }

    /// Tells the engine how the next song follows, if that has changed. Once in each tick.
    pub(super) fn plan_transition(&mut self) {
        self.tell_transition();
        let setting = self.transition();
        if setting.mode != TransitionMode::Mix || self.in_jam() {
            // the engine forgets a mix when the setting changes, and a jam changes it too
            self.mixing.told.iter_mut().for_each(|(_, follow)| *follow = Follow::AsSet);
            return;
        }
        self.mixing.load();
        if !self.is_entering() {
            self.mixing.entered = None;
        }
        let basis = Basis {
            setting,
            current: self.current.as_ref().map(|song| song.id),
            next: self.preload.map(|(index, _, id)| (index, id)),
            news: self.mixing.news,
            lyrics_rev: self.lyrics_rev,
            has_come_in: self.mixing.came_in.is_some(),
            list: Id::new((&self.playing_from, self.cfg.user_id)),
            revision: self.mixing.revision(),
        };
        let choice = match self.mixing.chosen {
            Some((of, choice)) if of == basis => choice,
            _ => self.choice(),
        };
        self.mixing.chosen = Some((basis, choice));
        let wanted = choice.follow;
        let depends_on_lyrics = matches!(wanted, Follow::Mix(_)) && !choice.is_own;
        if depends_on_lyrics {
            self.ask_for_lyrics();
        }

        let has_next = |song: u64| self.preload.is_some_and(|(_, _, id)| id == song);
        let Some((song, told)) = self.mixing.told.filter(|(song, _)| has_next(*song)) else { return };
        let may_be_lost = self.mixing.is_unsure && matches!(wanted, Follow::Mix(_));
        if wanted == told && !may_be_lost || self.mixing.entered.is_some() || self.loading.is_some() {
            return;
        }
        // each step of the slider would load the song anew
        let is_dragged = self.egui_ctx.as_ref().is_some_and(|ctx| ctx.input(|input| input.pointer.any_down()));
        let left = self.leaves_at(&told).min(self.leaves_at(&wanted)) - NOTICE - self.position;
        if is_dragged || left < 0.0 {
            return;
        }
        // the lyrics can ask for another mix, which would load the song once more
        if depends_on_lyrics && left > LYRICS_WAIT.as_secs_f64() {
            if let Some(wait) = self.awaits_lyrics() {
                if let Some(ctx) = &self.egui_ctx {
                    crate::ui::repaint_in(ctx, wait);
                }
                return;
            }
        }
        self.audio.send(AudioCmd::Refollow { track_id: song, follow: wanted });
        self.mixing.tell(song, wanted);
    }

    /// Second of the current song at which the next one begins.
    fn leaves_at(&self, follow: &Follow) -> f64 {
        match follow {
            Follow::AsSet => plan(self.transition(), self.duration).start_at,
            Follow::Gapless => self.duration,
            Follow::Mix(mix) => mix.leave,
        }
    }

    /// The two songs of the next transition.
    fn pair(&self) -> impl Iterator<Item = u64> {
        [self.current.as_ref().map(|song| song.id), self.preload.map(|(_, _, id)| id)].into_iter().flatten()
    }

    /// How long the choice still waits for lyrics of the two songs.
    fn awaits_lyrics(&self) -> Option<Duration> {
        let asked = self.pair().filter_map(|song| self.mixing.asked.iter().find(|asked| asked.song == song));
        let awaited = asked.filter(|asked| matches!(asked.lyrics, Answer::Awaited));
        awaited.map(|asked| LYRICS_WAIT.saturating_sub(asked.at.elapsed())).max().filter(|wait| !wait.is_zero())
    }

    /// For the page of the current song. What the choice has asked for is not asked for again, unless it failed.
    pub(super) fn load_info_of(&mut self, song: u64) {
        let is_mix = self.transition().mode == TransitionMode::Mix;
        let Some(asked) = self.mixing.asked.iter_mut().find(|asked| is_mix && asked.song == song) else {
            self.ask_about(song);
            return;
        };
        asked.is_shared = matches!(asked.lyrics, Answer::Awaited) || matches!(asked.credits, Answer::Awaited);
        let (has_failed, Asked { lyrics, credits, .. }) = (asked.has_failed(), asked.clone());
        self.credits = credits.known();
        if let Some(lyrics) = lyrics.known() {
            self.tidal_lyrics_arrived(Some(lyrics));
        }
        // no answer will wake the window
        if let Some(ctx) = &self.egui_ctx {
            ctx.request_repaint();
        }
        if has_failed {
            self.ask_about(song);
        }
    }

    fn ask_about(&mut self, song: u64) -> bool {
        let is_sent = self.net.send(Cmd::LoadTrackInfo { track_id: song });
        if is_sent {
            self.mixing.note_asked(song);
        }
        is_sent
    }

    /// Asks again, once, if a request failed that the page of `song` has not made itself.
    pub(super) fn repeats_info_of(&mut self, song: u64) -> bool {
        let failed = self.mixing.asked.iter_mut().find(|asked| asked.song == song && asked.has_failed());
        failed.is_some_and(|asked| std::mem::take(&mut asked.is_shared)) && self.ask_about(song)
    }

    /// For the current song too, because it may play without anybody seeing its lyrics.
    fn ask_for_lyrics(&mut self) {
        self.ask_for_lyrics_of(self.pair());
    }

    /// The automatic transition depends on them.
    pub(super) fn ask_for_lyrics_of(&mut self, songs: impl Iterator<Item = u64>) {
        if self.offline || self.cfg.stream_quality == StreamQuality::Low {
            return;
        }
        for song in songs {
            let is_asked = self.info_for == Some(song) || self.mixing.asked.iter().any(|asked| asked.song == song);
            if !is_asked {
                self.ask_about(song);
            }
        }
    }

    pub(super) fn entered(&mut self, song: u64) {
        if self.in_jam() || self.loading.is_some() {
            return;
        }
        let is_it = |(id, _): &(u64, Follow)| *id == song;
        if let Some((_, Follow::Mix(mix))) = self.mixing.told.filter(is_it).or(self.mixing.replaced.filter(is_it)) {
            self.mixing.entered = Some((song, mix));
        }
    }

    /// The next song sounds, and the engine takes no other one. The place is looked at because a seek takes the song
    /// back, and the engine can have reported it just before that.
    pub(super) fn is_entering(&self) -> bool {
        let is_near = |mix: Mix| (mix.leave - 2.0..=mix.leave + mix.length + 5.0).contains(&self.position);
        !self.in_jam() && self.mixing.entered.is_some_and(|(_, mix)| is_near(mix))
    }

    /// `track` has become the current song, whatever has happened to the queue since it began to sound.
    pub(super) fn go_on_with(&mut self, track: &Track) {
        let preloaded = self.preload.take();
        if self.queue.is_empty() {
            (self.queue, self.queue_index) = (vec![track.clone()], 0);
            self.queue_steps.clear();
            return;
        }
        let is_it = |index: usize| self.queue.get(index).is_some_and(|song| song.id == track.id);
        if let Some((index, place)) = self.nav().next().filter(|(index, _)| is_it(*index)) {
            self.queue_index = index;
            self.shuffle_pos = place.unwrap_or(self.shuffle_pos);
            return;
        }
        // it comes right after the last song, so that nothing is left out
        let is_shuffled = self.shuffled();
        if is_shuffled {
            let last = self.shuffle_pos;
            let later = last + 1..self.shuffle_order.len();
            if let Some(from) = later.chain(0..=last).find(|place| is_it(self.shuffle_order[*place])) {
                let index = self.shuffle_order.remove(from);
                self.shuffle_pos = if from <= last { last } else { last + 1 };
                self.shuffle_order.insert(self.shuffle_pos, index);
                self.queue_index = index;
                self.queue_steps.clear();
                return;
            }
        } else if let Some((index, ..)) = preloaded.filter(|(index, ..)| is_it(*index)) {
            self.queue_index = index;
            return;
        } else {
            let last = self.queue_index;
            let later = last + 1..self.queue.len();
            if let Some(from) = later.chain(0..=last).find(|index| is_it(*index)) {
                let song = self.queue.remove(from);
                self.queue_index = if from <= last { last } else { last + 1 };
                self.queue.insert(self.queue_index, song);
                self.queue_steps.clear();
                return;
            }
        }
        // the user has removed it
        let index = (self.queue_index + 1).min(self.queue.len());
        self.queue_insert(track.clone(), true);
        self.queue_steps.clear();
        self.queue_index = index;
        if is_shuffled {
            self.shuffle_pos += 1;
        } else if self.cfg.shuffle {
            self.rebuild_shuffle(index);
        }
    }
}

fn follows_on_album(old: &Track, new: &Track) -> bool {
    let album = |song: &Track| song.album.as_ref().map(|album| album.id).filter(|id| *id != 0);
    let is_next = old.track_number.zip(new.track_number).is_some_and(|(old, new)| new == old + 1);
    is_next && album(old).is_some() && album(old) == album(new)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, Sender};

    use eframe::egui::{vec2, Event, Modifiers, MouseWheelUnit, Pos2, Rect};

    use super::*;
    use crate::app::jam::tests::{in_jam, joins};
    use crate::app::pieces::started;
    use crate::app::pieces::waveform_tests::{answer, asked as streams_asked, listening, pass, short, until_idle, wav};
    use crate::app::sleep::Sleep;
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::audio::{Audio, AudioEv};
    use crate::beat::Grid;
    use crate::config::RepeatMode;
    use crate::discord::{Discord, DiscordCmd};
    use crate::model::StreamInfo;
    use crate::net::Ev;
    use crate::transition::own::{FirstBeat, Own};
    use crate::transition::{Curve, Kind, Tempo, Voice};

    /// 120 beats a minute, steady and loud until about 10 s before its end.
    fn shape(seconds: f64) -> Shape {
        let bars = ((seconds - 10.0) / 2.0).floor();
        Shape { seconds, sound_from: 0.02, loud_from: 0.02, loud_to: 0.02 + 2.0 * bars, grid: Some(Grid { beat: 0.5, first: 0.02, head: 3.0, tail: 3.0 }) }
    }

    /// 4 % slower than the others.
    fn slow() -> Shape {
        Shape { grid: Some(Grid { beat: 0.52, first: 0.02, head: 3.0, tail: 3.0 }), loud_to: 0.02 + 91.0 * 2.08, ..shape(200.0) }
    }

    fn name(follow: Follow) -> String {
        match follow {
            Follow::AsSet => "as set".into(),
            Follow::Gapless => "gapless".into(),
            Follow::Mix(mix) => format!("{:?} at {:.0}", mix.kind, mix.leave),
        }
    }

    /// The second of four songs plays, at 100 of 200 s.
    struct Evening {
        test: TestApp,
        asked: Receiver<AudioCmd>,
        said: Sender<AudioEv>,
        discord: Receiver<DiscordCmd>,
    }

    impl Evening {
        fn new(mode: TransitionMode) -> Self {
            let mut test = TestApp::new(vec2(1440.0, 900.0));
            test.app.cfg.set_transition(mode);
            let (audio, asked, said) = Audio::watched();
            let (discord, told) = Discord::watched();
            (test.app.audio, test.app.discord) = (audio, discord);
            let mut evening = Self { test, asked, said, discord: told };
            evening.frame();
            evening
        }

        /// All songs have a shape, and the engine has the next one.
        fn ready() -> Self {
            let mut evening = Self::asking();
            [2, 3].into_iter().for_each(|id| evening.fail(id));
            evening.preload();
            evening.test.app.cfg.crossfade_secs = 6.0;
            evening.commands();
            evening.requests();
            evening
        }

        /// All songs have a shape, and TIDAL has not answered yet.
        fn asking() -> Self {
            let mut evening = Self::new(TransitionMode::Mix);
            (1..=4).for_each(|id| evening.know(id));
            evening.frame();
            evening
        }

        /// TIDAL gives no lyrics.
        fn fail(&mut self, id: u64) {
            self.test.events.send(Ev::Lyrics { track_id: id, lyrics: None }).unwrap();
            self.frame();
        }

        fn credit(&mut self, id: u64) {
            self.credits(id, Some(vec![CreditGroup { role: "Composer".into(), people: vec![("Ann".into(), None)] }]));
        }

        fn credits(&mut self, id: u64, groups: Option<Vec<CreditGroup>>) {
            self.test.events.send(Ev::Credits { track_id: id, groups }).unwrap();
            self.frame();
        }

        fn begins(&mut self, id: u64) {
            (self.test.app.current, self.test.app.queue_index) = (Some(song(id)), id as usize - 1);
            self.test.app.preload = None;
        }

        /// The songs whose lyrics and credits TIDAL was asked for.
        fn infos(&mut self) -> Vec<String> {
            self.requests().into_iter().filter(|asked| asked.starts_with("lyrics")).collect()
        }

        fn know(&mut self, id: u64) {
            self.test.app.mixing.shape_arrived(id, Some(shape(200.0)));
        }

        fn frame(&mut self) {
            self.test.frame(vec![]);
        }

        /// The stream of the next song is there.
        fn preload(&mut self) {
            let (_, _, id) = self.test.app.preload.expect("a next song");
            self.test.app.stream_ready(id, StreamInfo::default(), true);
        }

        fn say(&mut self, event: AudioEv) {
            self.said.send(event).unwrap();
            self.frame();
        }

        fn takes_over(&mut self, id: u64, fade: f32, start: f64) {
            let mut event = started(id);
            if let AudioEv::Started { fade: length, start: at, .. } = &mut event {
                (*length, *at) = (fade, start);
            }
            self.say(event);
        }

        /// What the engine was told about the next song.
        fn commands(&mut self) -> Vec<String> {
            let named = |cmd| match cmd {
                AudioCmd::Preload { track, follow, .. } => Some(format!("preload {}, {}", track.id, name(follow))),
                AudioCmd::Refollow { track_id, follow } => Some(format!("refollow {track_id}, {}", name(follow))),
                AudioCmd::ClearPreload => Some("clear".into()),
                _ => None,
            };
            self.asked.try_iter().filter_map(named).collect()
        }

        /// The streams of next songs and the lyrics that TIDAL was asked for.
        fn requests(&mut self) -> Vec<String> {
            let named = |cmd| match cmd {
                Cmd::ResolveTrack { track_id, .. } => Some(format!("stream {track_id}")),
                Cmd::LoadTrackInfo { track_id } => Some(format!("lyrics {track_id}")),
                _ => None,
            };
            std::iter::from_fn(|| self.test.commands.try_recv().ok()).filter_map(named).collect()
        }

        fn sing(&mut self, id: u64, lines: &[(f64, &str)]) {
            let synced = lines.iter().map(|(at, line)| (*at, (*line).into())).collect();
            let lyrics = Lyrics { word_times: Vec::new(), plain: String::new(), synced };
            self.test.events.send(Ev::Lyrics { track_id: id, lyrics: Some(lyrics) }).unwrap();
            self.frame();
        }

        fn follow(&mut self) -> String {
            self.test.app.preload = None;
            self.frame();
            name(self.test.app.follow())
        }
    }

    fn on_album(app: &mut App, id: u64, album: u64, number: u32) {
        for song in app.queue.iter_mut().chain(&mut app.current).filter(|song| song.id == id) {
            song.album.as_mut().unwrap().id = album;
            song.track_number = Some(number);
        }
    }

    #[test]
    fn each_pair_of_songs_gets_its_transition() {
        type Case = (&'static str, fn(&mut App), &'static str);
        let cases: [Case; 14] = [
            ("two songs", |_| (), "Rise at 174"),
            ("the setting is Gapless", |app| app.cfg.set_transition(TransitionMode::Off), "as set"),
            ("the setting is Crossfade", |app| app.cfg.set_transition(TransitionMode::Crossfade), "as set"),
            ("the next one is not known", |app| app.queue[2] = song(9), "as set"),
            ("the current one is not known", |app| app.current = Some(song(9)), "as set"),
            ("a short one", |app| app.mixing.shape_arrived(3, Some(shape(59.0))), "as set"),
            ("an album in its order", |app| [(2, 7), (3, 8)].map(|(id, number)| on_album(app, id, 5, number)).into_iter().collect(), "gapless"),
            ("an album with one left out", |app| [(2, 7), (3, 9)].map(|(id, number)| on_album(app, id, 5, number)).into_iter().collect(), "Rise at 174"),
            ("numbers of two albums", |app| [(2, 5, 7), (3, 6, 8)].map(|(id, album, number)| on_album(app, id, album, number)).into_iter().collect(), "Rise at 174"),
            (
                "shuffle inside an album",
                |app| {
                    (1..=4).for_each(|id| on_album(app, id, 5, id as u32));
                    (app.cfg.shuffle, app.shuffle_order, app.shuffle_pos) = (true, vec![1, 3, 0, 2], 0);
                },
                "Rise at 174",
            ),
            ("one song on repeat", |app| app.cfg.repeat = RepeatMode::One, "as set"),
            ("a queue of one song", |app| (app.queue, app.queue_index) = (vec![song(2)], 0), "as set"),
            ("a queue of one song that repeats", |app| (app.queue, app.queue_index, app.cfg.repeat) = (vec![song(2)], 0, RepeatMode::All), "gapless"),
            ("the last song", |app| (app.queue_index, app.current) = (3, Some(song(4))), "as set"),
        ];
        for (what, change, expected) in cases {
            let mut evening = Evening::ready();
            change(&mut evening.test.app);
            assert_eq!(evening.follow(), expected, "{what}");
        }

        let (mut test, _) = in_jam(4);
        test.app.cfg.set_transition(TransitionMode::Mix);
        test.frame(vec![]);
        assert_eq!(name(test.app.follow()), "gapless", "a jam");
    }

    #[test]
    fn a_playlist_can_be_mixed_by_itself() {
        let settings = |evening: &Evening| evening.asked.try_iter().filter_map(|cmd| if let AudioCmd::SetTransition(told) = cmd { Some(told.mode) } else { None }).collect::<Vec<_>>();
        for global in [TransitionMode::Off, TransitionMode::Crossfade] {
            let mut evening = Evening::ready();
            evening.test.app.cfg.set_transition(global);
            evening.test.app.playing_from = Some("Evening".into());
            evening.frame();
            settings(&evening);

            evening.test.app.set_mixes("Morning", true);
            assert_eq!(evening.follow(), "as set", "{global:?}: another list is mixed");
            assert!(settings(&evening).is_empty(), "{global:?}");
            evening.test.app.set_mixes("Evening", true);
            assert_eq!(settings(&evening), [TransitionMode::Mix], "{global:?}: before the next song can arrive");
            assert_eq!(evening.follow(), "Rise at 174", "{global:?}");
            assert!(settings(&evening).is_empty(), "{global:?}");
            assert!(evening.test.app.cfg.transition().mode == global && evening.test.app.dirty, "{global:?}");

            evening.test.app.playing_from = None;
            assert_eq!(evening.follow(), "as set", "{global:?}: a queue without a list");
            evening.test.app.playing_from = Some("Evening".into());
            evening.frame();
            assert_eq!(settings(&evening), [global, TransitionMode::Mix], "{global:?}");
            evening.test.app.set_mixes("Evening", false);
            assert_eq!(evening.follow(), "as set", "{global:?}");
            assert_eq!(settings(&evening), [global], "{global:?}");
        }
    }

    #[test]
    fn the_engine_knows_that_a_list_is_mixed_before_it_gets_a_song_of_it() {
        let mut evening = Evening::new(TransitionMode::Off);
        evening.test.app.set_mixes("Evening", true);
        evening.test.app.downloads.save(&short(3), &wav());
        evening.asked.try_iter().for_each(drop);
        evening.test.app.play_tracks(vec![short(3), short(4)], 0, Some("Evening".into()));
        let told: Vec<_> = evening.asked.try_iter().filter_map(|cmd| match cmd {
            AudioCmd::SetTransition(told) => Some(format!("{:?}", told.mode)),
            AudioCmd::Load { .. } => Some("load".into()),
            _ => None,
        }).collect();
        assert_eq!(told, ["Mix", "load"]);
    }

    #[test]
    fn a_mixed_list_is_not_mixed_in_a_jam_and_is_again_after_it() {
        let mut evening = Evening::ready();
        evening.test.app.cfg.set_transition(TransitionMode::Crossfade);
        (evening.test.app.playing_from, evening.test.app.cfg.mix_lists) = (Some("Evening".into()), vec!["Evening".into()]);
        evening.frame();
        let setting = |evening: &mut Evening| {
            evening.frame();
            evening.asked.try_iter().filter_map(|cmd| if let AudioCmd::SetTransition(told) = cmd { Some(told.mode) } else { None }).last()
        };
        setting(&mut evening);
        evening.test.app.join_silent_jam();
        assert_eq!(setting(&mut evening), Some(TransitionMode::Off));
        evening.test.app.jam_leave(None);
        assert_eq!(setting(&mut evening), Some(TransitionMode::Mix));
    }

    #[test]
    fn a_song_that_runs_at_another_tempo_is_left_as_set() {
        let mut evening = Evening::ready();
        evening.test.app.mixing.shape_arrived(2, Some(shape(62.0)));
        evening.test.app.position = 20.0;
        assert_eq!(evening.follow(), "Rise at 36");
        let Follow::Mix(mix) = evening.test.app.follow() else { panic!("a mix") };
        // back at its own tempo after 36.8 s
        evening.test.app.mixing.came_in = Some(Mix { enter: 0.0, tempo: Tempo { speed: 1.05, hold: 16.0, glide: 19.5 }, ..mix });
        assert_eq!(evening.follow(), "as set");
        evening.test.app.mixing.came_in = Some(Mix { enter: 0.0, tempo: Tempo { speed: 1.05, hold: 16.0, glide: 10.0 }, ..mix });
        assert_eq!(evening.follow(), "Rise at 36");
    }

    #[test]
    fn songs_are_analysed_although_nobody_sees_them() {
        type Hide = (&'static str, fn(&mut App));
        let ways: [Hide; 3] = [
            ("the window is hidden", |app| app.window_hidden = true),
            ("the waveforms are off", |app| app.cfg.whole_waveform = false),
            ("the detail view is closed", |app| app.now_open = false),
        ];
        for (what, hide) in ways {
            for mode in [TransitionMode::Off, TransitionMode::Crossfade, TransitionMode::Mix] {
                let (mut test, _said) = listening();
                // as if Mix had been on before
                test.app.mixing.shape_arrived(9, None);
                test.app.cfg.set_transition(mode);
                hide(&mut test.app);
                pass(&mut test, 1.9);
                assert!(streams_asked(&mut test).is_empty(), "{what}, {mode:?}: too early");
                pass(&mut test, 0.2);
                let is_mix = mode == TransitionMode::Mix;
                assert_eq!(streams_asked(&mut test), Vec::from_iter(is_mix.then_some(2)), "{what}, {mode:?}");
                if !is_mix {
                    continue;
                }
                // 3 s are too short for a shape, and trying again would not help
                let (file, _) = crate::audio::test_server(std::sync::Arc::new(wav()), true);
                for id in [2, 3] {
                    answer(&mut test, id, &file);
                    until_idle(&mut test);
                    pass(&mut test, 10.0);
                    assert_eq!(streams_asked(&mut test), Vec::from_iter((id == 2).then_some(3)), "{what}, after {id}");
                }
                pass(&mut test, 3600.0);
                assert!(streams_asked(&mut test).is_empty(), "{what}");
            }
        }
    }

    #[test]
    fn a_kept_shape_needs_no_load() {
        let hidden = || {
            let (mut test, said) = listening();
            test.app.cfg.set_transition(TransitionMode::Mix);
            test.app.window_hidden = true;
            test.frame(vec![]);
            (test, said)
        };
        let (mut test, _said) = hidden();
        test.app.mixing.shape_arrived(2, Some(shape(200.0)));
        pass(&mut test, 3.0);
        assert_eq!(streams_asked(&mut test), [3]);
        let (mut test, _said) = hidden();
        (2..=3).for_each(|id| test.app.mixing.shape_arrived(id, Some(shape(200.0))));
        pass(&mut test, 3.0);
        assert!(streams_asked(&mut test).is_empty());
    }

    #[test]
    fn data_saver_analyses_only_saved_songs() {
        for is_saved in [false, true] {
            let (mut test, _said) = listening();
            test.app.cfg.set_transition(TransitionMode::Mix);
            (test.app.cfg.stream_quality, test.app.cfg.word_lyrics, test.app.window_hidden) = (StreamQuality::Low, true, true);
            if is_saved {
                test.app.downloads.save(&short(3), &wav());
            }
            test.frame(vec![]);
            pass(&mut test, 3.0);
            assert_eq!(test.app.waveforms.loads(), is_saved.then_some(3));
            until_idle(&mut test);
            pass(&mut test, 3.0);
            assert!(streams_asked(&mut test).is_empty(), "saved: {is_saved}");
        }
    }

    #[test]
    fn nothing_is_analysed_for_a_jam() {
        for is_jam in [false, true] {
            let (mut test, _said) = listening();
            test.app.cfg.set_transition(TransitionMode::Mix);
            test.app.window_hidden = true;
            test.frame(vec![]);
            if is_jam {
                test.app.join_silent_jam();
            }
            (test.app.current, test.app.loading) = (Some(short(2)), None);
            pass(&mut test, 3.0);
            assert_eq!(streams_asked(&mut test), Vec::from_iter((!is_jam).then_some(2)), "jam: {is_jam}");
        }
    }

    #[test]
    fn a_song_is_analysed_once_and_forgotten_with_the_account() {
        let _dir = crate::cache::test_dir();
        let (mut test, _said) = listening();
        test.app.cfg.set_transition(TransitionMode::Mix);
        for song in test.app.queue.iter_mut().chain(&mut test.app.current) {
            song.duration = 40;
        }
        test.app.window_hidden = true;
        test.frame(vec![]);
        pass(&mut test, 3.0);
        assert_eq!(streams_asked(&mut test), [2]);
        let (file, _) = crate::audio::test_server(std::sync::Arc::new(crate::envelope::tests::clicks(40.0)), true);
        answer(&mut test, 2, &file);
        until_idle(&mut test);
        assert!(!test.app.lacks_shape(2) && test.app.lacks_shape(3));
        test.app.finish();
        assert!(Shapes::load().get(2).is_some_and(|shape| shape.grid.is_some()));
        test.app.logout();
        test.app.finish();
        assert_eq!(Shapes::load().get(2), None);
    }

    #[test]
    fn a_cleared_cache_costs_a_new_analysis_and_not_the_transition() {
        let _dir = crate::cache::test_dir();
        let mut evening = Evening::ready();
        evening.test.app.mixing.shape_arrived(9, None);
        evening.frame();
        assert!(!evening.test.app.mixing.notes("Morning").tempos.is_empty());
        evening.test.app.mixing.clear_shapes();
        assert!(evening.test.app.mixing.notes("Morning").tempos.is_empty());
        crate::cache::clear();
        evening.frame();
        assert!([2, 3, 9].into_iter().all(|id| evening.test.app.lacks_shape(id)));
        assert!(evening.commands().is_empty(), "what was chosen stands");
        evening.test.app.finish();
        assert_eq!(Shapes::load().get(2), None);
    }

    #[test]
    fn the_lyrics_of_both_songs_are_asked_for_once() {
        for mode in [TransitionMode::Crossfade, TransitionMode::Mix] {
            let mut evening = Evening::new(mode);
            evening.preload();
            evening.know(2);
            evening.frame();
            assert_eq!(evening.requests(), ["stream 3"], "{mode:?}: nobody needs the lyrics yet");
            evening.know(3);
            (0..10).for_each(|_| evening.frame());
            let expected: &[&str] = if mode == TransitionMode::Mix { &["lyrics 2", "lyrics 3"] } else { &[] };
            assert_eq!(evening.requests(), expected, "{mode:?}");
        }
        let mut evening = Evening::new(TransitionMode::Mix);
        evening.test.app.cfg.stream_quality = StreamQuality::Low;
        evening.preload();
        (2..=3).for_each(|id| evening.know(id));
        (0..10).for_each(|_| evening.frame());
        assert_eq!(evening.requests(), ["stream 3"], "with data saver");
    }

    /// A song in which somebody sings from its beginning to its end.
    fn all_the_time() -> Vec<(f64, &'static str)> {
        (0..66).map(|n| (3.0 * f64::from(n), "so many words in each of the lines")).collect()
    }

    /// The engine has song 3 as set, and then both shapes are there.
    fn late_shapes(position: f64) -> Evening {
        let mut evening = Evening::new(TransitionMode::Mix);
        evening.know(2);
        evening.frame();
        evening.preload();
        assert_eq!(evening.commands(), ["preload 3, as set"]);
        evening.test.app.position = position;
        evening.know(3);
        (0..10).for_each(|_| evening.frame());
        evening
    }

    #[test]
    fn the_next_song_is_loaded_for_its_mix_once_the_lyrics_are_there() {
        let mut evening = late_shapes(100.0);
        assert!(evening.commands().is_empty(), "no lyrics yet");
        evening.sing(3, &all_the_time());
        assert!(evening.commands().is_empty(), "those of the current song are still missing");
        evening.sing(2, &all_the_time());
        (0..10).for_each(|_| evening.frame());
        let told = evening.commands();
        assert!(told.len() == 1 && told[0].starts_with("refollow 3, Echo"), "two voices: {told:?}");

        let mut evening = late_shapes(100.0);
        [2, 3].into_iter().for_each(|id| evening.fail(id));
        (0..10).for_each(|_| evening.frame());
        assert_eq!(evening.commands(), ["refollow 3, Rise at 174"], "both requests failed");
    }

    #[test]
    fn the_lyrics_are_waited_for_no_longer_than_there_is_time() {
        let mut evening = late_shapes(100.0);
        let ask_before = |evening: &mut Evening, seconds: f64| {
            let ago = Duration::from_secs_f64(seconds);
            evening.test.app.mixing.asked.iter_mut().for_each(|asked| asked.at -= ago);
            evening.frame();
        };
        ask_before(&mut evening, 4.0);
        assert!(evening.commands().is_empty(), "after 4 s");
        ask_before(&mut evening, 1.0);
        assert_eq!(evening.commands(), ["refollow 3, Rise at 174"], "after 5 s");

        // the last moment for another transition is at 164 s
        for (position, is_told) in [(158.0, false), (159.5, true), (163.5, true), (165.0, false)] {
            assert_eq!(late_shapes(position).commands().len(), usize::from(is_told), "at {position}");
        }
        let mut evening = late_shapes(158.0);
        evening.test.app.position = 159.5;
        evening.frame();
        assert_eq!(evening.commands(), ["refollow 3, Rise at 174"], "the song has come too far to wait");
    }

    /// The page of the current song is open, and what it shows of TIDAL: lines of the lyrics and groups of credits.
    fn page(evening: &mut Evening) -> (Option<usize>, Option<usize>) {
        evening.test.app.now_open = true;
        (0..3).for_each(|_| evening.frame());
        let app = &evening.test.app;
        (app.tidal_lyrics.as_ref().map(|lyrics| lyrics.synced.len()), app.credits.as_ref().map(Vec::len))
    }

    #[test]
    fn lyrics_and_credits_are_asked_for_once() {
        let (lyrics, begins) = (Evening::infos, Evening::begins);

        // the choice first, and its answers are there before the page
        let mut evening = Evening::asking();
        assert_eq!(lyrics(&mut evening), ["lyrics 2", "lyrics 3"]);
        for id in [2, 3] {
            evening.sing(id, &all_the_time()[..id as usize]);
            evening.credit(id);
        }
        assert_eq!(page(&mut evening), (Some(2), Some(1)));
        assert!(evening.test.app.lyrics.is_some(), "they are shown");
        begins(&mut evening, 3);
        assert_eq!(page(&mut evening), (Some(3), Some(1)));
        assert_eq!(lyrics(&mut evening), ["lyrics 4"]);

        // the page opens before the answers
        let mut evening = Evening::asking();
        assert_eq!(page(&mut evening), (None, None));
        evening.sing(2, &all_the_time()[..2]);
        evening.credit(2);
        assert_eq!(page(&mut evening), (Some(2), Some(1)));
        assert_eq!(lyrics(&mut evening), ["lyrics 2", "lyrics 3"]);

        // the page first
        let mut evening = Evening::new(TransitionMode::Mix);
        page(&mut evening);
        assert_eq!(lyrics(&mut evening), ["lyrics 2"]);
        (1..=4).for_each(|id| evening.know(id));
        assert_eq!(page(&mut evening), (None, None));
        assert_eq!(lyrics(&mut evening), ["lyrics 3"]);
        evening.sing(2, &all_the_time()[..2]);
        for id in [3, 2] {
            begins(&mut evening, id);
            page(&mut evening);
        }
        assert_eq!(evening.test.app.tidal_lyrics.as_ref().map(|lyrics| lyrics.synced.len()), Some(2));
        assert_eq!(lyrics(&mut evening), ["lyrics 4"], "the song before plays again");

        // nothing else would draw the page again
        let mut evening = Evening::asking();
        evening.sing(2, &all_the_time());
        evening.test.app.playing = false;
        (0..100).for_each(|_| evening.frame());
        let (tell, wakes) = std::sync::mpsc::channel();
        evening.test.ctx.set_request_repaint_callback(move |info| tell.send(info.delay).unwrap());
        evening.test.app.load_info_of(2);
        assert_eq!(wakes.try_iter().collect::<Vec<_>>(), [Duration::ZERO]);

        // the page tries again what has failed, and the choice does not
        let mut evening = Evening::asking();
        [2, 3].into_iter().for_each(|id| evening.fail(id));
        (0..10).for_each(|_| evening.frame());
        assert_eq!(lyrics(&mut evening), ["lyrics 2", "lyrics 3"]);
        page(&mut evening);
        assert_eq!(lyrics(&mut evening), ["lyrics 2"]);
    }

    #[test]
    fn credits_that_failed_are_asked_for_again() {
        for (groups, expected) in [(None, true), (Some(vec![]), false)] {
            let mut evening = Evening::asking();
            evening.fail(2);
            evening.sing(3, &all_the_time()[..3]);
            evening.credits(3, groups);
            evening.infos();
            evening.begins(3);
            assert_eq!(page(&mut evening), (Some(3), (!expected).then_some(0)), "the lyrics are known");
            let asked = evening.infos();
            assert_eq!(asked.contains(&"lyrics 3".to_owned()), expected, "{asked:?}");
            if expected {
                evening.fail(3);
                evening.credit(3);
                evening.credits(3, None);
                assert_eq!(page(&mut evening), (Some(3), Some(1)), "a failure takes nothing away");
                evening.begins(2);
                page(&mut evening);
                evening.infos();
                evening.begins(3);
                assert_eq!(page(&mut evening), (Some(3), Some(1)));
                assert_eq!(evening.infos(), [""; 0], "both are known now");
            }
        }
    }

    #[test]
    fn the_page_repeats_a_request_that_fails_after_the_song_began() {
        // the lyrics fail, or only the credits
        for has_lyrics in [false, true] {
            let mut evening = Evening::asking();
            evening.infos();
            evening.begins(3);
            assert_eq!(page(&mut evening), (None, None));
            assert_eq!(evening.infos(), ["lyrics 4"], "the one of the choice is still open");
            let fails =|evening: &mut Evening| {
                if has_lyrics { evening.sing(3, &all_the_time()[..3]) } else { evening.fail(3) }
                evening.credits(3, None);
            };
            fails(&mut evening);
            assert_eq!(evening.infos(), ["lyrics 3"], "lyrics: {has_lyrics}");
            assert_eq!(page(&mut evening).0, has_lyrics.then_some(3), "not said to have none");
            fails(&mut evening);
            assert_eq!(page(&mut evening), (Some(if has_lyrics { 3 } else { 0 }), Some(0)));
            assert_eq!(evening.infos(), [""; 0], "lyrics: {has_lyrics}: once");
        }

        // nobody looks at the song
        let mut evening = Evening::asking();
        page(&mut evening);
        evening.infos();
        evening.fail(3);
        evening.credits(3, None);
        assert_eq!(evening.infos(), [""; 0]);

        // the page's own request
        let mut evening = Evening::new(TransitionMode::Mix);
        page(&mut evening);
        evening.fail(2);
        evening.credits(2, None);
        assert_eq!(page(&mut evening), (Some(0), Some(0)));
        assert_eq!(evening.infos(), ["lyrics 2"]);
    }

    #[test]
    fn without_mix_the_page_asks_for_each_song_that_it_shows() {
        for mode in [TransitionMode::Off, TransitionMode::Crossfade] {
            let mut evening = Evening::new(mode);
            for id in [2, 3, 2] {
                evening.test.app.current = Some(song(id));
                page(&mut evening);
                evening.sing(id, &all_the_time());
                evening.credit(id);
            }
            assert_eq!(evening.infos(), ["lyrics 2", "lyrics 3", "lyrics 2"], "{mode:?}");
            evening.test.app.current = Some(song(3));
            page(&mut evening);
            evening.fail(3);
            evening.credits(3, None);
            assert_eq!(page(&mut evening), (Some(0), Some(0)), "{mode:?}");
            assert_eq!(evening.infos(), ["lyrics 3"], "{mode:?}");
        }
    }

    #[test]
    fn the_lyrics_of_the_next_song_serve_the_choice_and_nothing_else() {
        let mut evening = Evening::ready();
        evening.test.app.info_for = Some(2);
        let all_the_time = all_the_time();
        evening.sing(3, &all_the_time);
        assert!(evening.test.app.lyrics.is_none() && evening.test.app.tidal_lyrics.is_none(), "they are not those of the current song");
        assert_eq!(evening.commands(), [""; 0], "one song may sing");
        evening.sing(2, &all_the_time);
        let told = evening.commands();
        assert!(told.len() == 1 && told[0].starts_with("refollow 3, Echo"), "two voices: {told:?}");
        evening.frame();
        assert!(evening.commands().is_empty());
        let shown = evening.test.app.tidal_lyrics.as_ref().map(|lyrics| lyrics.synced.len());
        assert_eq!(shown, Some(66), "those of the current song are shown");
    }

    #[test]
    fn a_late_shape_changes_the_transition_once() {
        let mut evening = late_shapes(100.0);
        [2, 3].into_iter().for_each(|id| evening.fail(id));
        assert_eq!(evening.commands(), ["refollow 3, Rise at 174"]);
        (0..10).for_each(|_| evening.frame());
        assert!(evening.commands().is_empty(), "nothing is new");

        for (position, expected) in [(164.0, 1), (165.1, 0)] {
            let mut evening = Evening::new(TransitionMode::Mix);
            evening.know(2);
            evening.frame();
            evening.preload();
            evening.commands();
            evening.test.app.position = position;
            evening.know(3);
            evening.frame();
            assert_eq!(evening.commands().len(), expected, "at {position}");
        }
    }

    #[test]
    fn a_song_that_comes_late_follows_without_a_transition() {
        let mut evening = Evening::ready();
        evening.test.app.position = 166.0;
        evening.preload();
        assert_eq!(evening.commands(), ["preload 3, gapless"]);
        evening.frame();
        assert!(evening.commands().is_empty());
    }

    #[test]
    fn a_seek_away_from_the_transition_brings_it_back() {
        let mut evening = Evening::ready();
        evening.test.app.seek(173.5);
        evening.frame();
        assert!(evening.commands().is_empty(), "too late for another one");
        evening.test.app.seek(50.0);
        (0..10).for_each(|_| evening.frame());
        assert_eq!(evening.commands(), ["refollow 3, Rise at 174"]);
    }

    #[test]
    fn the_queue_goes_on_after_the_song_that_has_entered() {
        type Change = (&'static str, fn(&mut App), Option<u64>);
        let changes: [Change; 9] = [
            ("nothing", |_| (), Some(4)),
            ("another song plays next", |app| app.queue_insert(song(9), true), Some(9)),
            ("it is removed", |app| app.queue_remove(2), Some(4)),
            ("a song before it is removed", |app| app.queue_remove(0), Some(4)),
            ("all that follows is removed", |app| (0..2).for_each(|_| app.queue_remove(2)), None),
            ("shuffle", |app| (app.cfg.shuffle, app.shuffle_order, app.shuffle_pos) = (true, vec![1, 0, 3, 2], 0), Some(1)),
            ("shuffle, and another song plays next", |app| {
                (app.cfg.shuffle, app.shuffle_order, app.shuffle_pos) = (true, vec![1, 2, 3, 0], 0);
                app.queue_insert(song(9), true);
            }, Some(9)),
            ("this song repeats", |app| app.cfg.repeat = RepeatMode::One, None),
            ("the queue is gone", |app| app.queue.clear(), None),
        ];
        for (what, change, after) in changes {
            let mut evening = Evening::ready();
            evening.test.app.position = 175.0;
            evening.say(AudioEv::Entered { track_id: 3 });
            assert_eq!(evening.test.app.current.as_ref().map(|song| song.id), Some(2), "{what}");
            change(&mut evening.test.app);
            (0..3).for_each(|_| evening.frame());
            assert!(evening.commands().is_empty() && evening.requests().is_empty(), "{what}: the engine listens to nothing now");
            evening.takes_over(3, 16.0, 9.6);
            let app = &evening.test.app;
            assert_eq!((app.current.as_ref().map(|song| song.id), app.queue.get(app.queue_index).map(|song| song.id)), (Some(3), Some(3)), "{what}");
            let next = app.peek_next().and_then(|(index, _)| app.queue.get(index)).map(|song| song.id);
            assert_eq!(next, after, "{what}");
            if app.shuffled() {
                assert_eq!(app.shuffle_order[app.shuffle_pos], app.queue_index, "{what}");
            }
            assert_eq!(evening.test.app.preload.map(|(_, _, id)| id), after, "{what}: the next one is loaded");
        }
    }

    #[test]
    fn the_sleep_timer_goes_with_a_mix_that_has_begun() {
        let mut evening = Evening::ready();
        evening.test.app.position = 175.0;
        evening.say(AudioEv::Entered { track_id: 3 });
        evening.test.app.set_sleep(Some(Sleep::AfterSong));
        evening.frame();
        assert!(evening.commands().is_empty(), "the engine listens to nothing now");
        evening.takes_over(3, 16.0, 9.6);
        (0..3).for_each(|_| evening.frame());
        let app = &evening.test.app;
        assert_eq!((app.current.as_ref().map(|song| song.id), app.sleep, app.preload), (Some(3), Some(Sleep::AfterSong), None));
        evening.say(AudioEv::Ended);
        let app = &evening.test.app;
        assert_eq!((app.current.as_ref().map(|song| song.id), app.playing, app.sleep), (Some(4), false, None));
    }

    fn ids(app: &App) -> Vec<u64> {
        app.queue.iter().map(|song| song.id).collect()
    }

    #[test]
    fn a_song_that_has_entered_leaves_the_queue_of_a_jam_alone() {
        let rooms: [(&str, &[u32], Option<u32>); 4] = [
            ("nothing plays", &[11, 12, 13], None),
            ("another song plays, and the clock is unknown", &[11, 12, 13], Some(12)),
            ("nothing plays, and the song comes later", &[11, 12, 13, 3], None),
            ("another song plays, and the song comes later", &[11, 12, 13, 3], Some(11)),
        ];
        // after a frame in the jam the app has given up its own next song
        for ((what, songs, playing), frames) in rooms.into_iter().flat_map(|room| [(room, 0), (room, 1)]) {
            let mut evening = Evening::ready();
            evening.test.app.position = 175.0;
            evening.say(AudioEv::Entered { track_id: 3 });
            let mut ops = joins(&mut evening.test, songs, playing);
            (0..frames).for_each(|_| evening.frame());
            let index = evening.test.app.queue_index;
            evening.takes_over(3, 16.0, 9.6);
            let expected: Vec<u64> = songs.iter().map(|id| u64::from(*id)).collect();
            assert_eq!((ids(&evening.test.app), evening.test.app.queue_index), (expected, index), "{what}");
            assert!(ops().is_empty(), "{what}");
        }
    }

    #[test]
    fn a_jam_forgets_the_song_that_has_entered() {
        let mut evening = Evening::ready();
        evening.test.app.position = 175.0;
        evening.say(AudioEv::Entered { track_id: 3 });
        evening.test.app.join_silent_jam();
        evening.test.app.jam = None;
        assert!(!evening.test.app.is_entering());
        evening.test.app.join_silent_jam();
        evening.say(AudioEv::Entered { track_id: 3 });
        evening.test.app.jam = None;
        assert!(!evening.test.app.is_entering(), "the engine had said so before");
    }

    #[test]
    fn a_song_that_enters_just_as_it_is_replaced_is_followed_by_the_new_one() {
        let mut evening = Evening::ready();
        evening.test.app.mixing.shape_arrived(3, Some(slow()));
        evening.frame();
        evening.test.app.position = 175.0;
        evening.test.app.queue_insert(song(9), true);
        evening.frame();
        evening.preload();
        evening.say(AudioEv::Entered { track_id: 3 });
        evening.takes_over(3, 16.0, 9.98);
        let app = &evening.test.app;
        assert_eq!((app.current.as_ref().map(|song| song.id), ids(app), app.queue_index), (Some(3), vec![1, 2, 3, 9, 4], 2));
        assert_eq!(app.preload.map(|(_, _, id)| id), Some(9));
        assert!((app.mixing.speed(9.98) - 1.04).abs() < 1e-9, "{}", app.mixing.speed(9.98));

        // without a mix nobody says that it enters
        let mut evening = Evening::ready();
        for (id, number) in [(2, 7), (3, 8)] {
            on_album(&mut evening.test.app, id, 5, number);
        }
        evening.test.app.queue_insert(song(9), true);
        evening.frame();
        evening.preload();
        evening.takes_over(3, 0.0, 0.0);
        let app = &evening.test.app;
        assert_eq!((app.current.as_ref().map(|song| song.id), ids(app), app.queue_index), (Some(3), vec![1, 2, 3, 9, 4], 2));
    }

    #[test]
    fn a_song_that_has_entered_is_in_the_queue_once() {
        for is_shuffled in [false, true] {
            let mut evening = Evening::ready();
            evening.test.app.position = 175.0;
            evening.say(AudioEv::Entered { track_id: 3 });
            let app = &mut evening.test.app;
            if is_shuffled {
                (app.cfg.shuffle, app.shuffle_order, app.shuffle_pos) = (true, vec![2, 0, 1, 3], 2);
            } else {
                app.queue = [3, 1, 2, 4].map(song).into();
                app.queue_index = 2;
            }
            evening.takes_over(3, 16.0, 9.6);
            let app = &evening.test.app;
            assert_eq!((app.queue.len(), app.queue[app.queue_index].id), (4, 3), "shuffled: {is_shuffled}");
            let next = app.peek_next().map(|(index, _)| app.queue[index].id);
            assert_eq!(next, Some(4), "shuffled: {is_shuffled}");
        }
    }

    #[test]
    fn the_queue_goes_on_in_its_own_order_when_shuffle_ends_meanwhile() {
        let mut evening = Evening::ready();
        let app = &mut evening.test.app;
        app.queue.push(song(5));
        (app.cfg.shuffle, app.shuffle_order, app.shuffle_pos, app.preload) = (true, vec![1, 3, 0, 2, 4], 0, None);
        evening.frame();
        evening.preload();
        evening.test.app.position = 175.0;
        evening.say(AudioEv::Entered { track_id: 4 });
        evening.test.app.cfg.shuffle = false;
        evening.takes_over(4, 16.0, 9.6);
        let app = &evening.test.app;
        assert_eq!((app.queue_index, app.peek_next()), (3, Some((4, None))));
    }

    #[test]
    fn a_seek_takes_the_song_that_has_entered_back() {
        // the second place is just before the transition
        for to in [20.0, 173.0] {
            let mut evening = Evening::ready();
            evening.test.app.position = 175.0;
            evening.say(AudioEv::Entered { track_id: 3 });
            evening.test.app.seek(to);
            evening.test.app.queue_remove(2);
            evening.frame();
            assert_eq!(evening.commands(), ["clear"], "to {to}");
        }

        // the engine had said so before it heard of the seek
        let mut evening = Evening::ready();
        evening.test.app.position = 175.0;
        evening.test.app.seek(20.0);
        evening.say(AudioEv::Entered { track_id: 3 });
        evening.test.app.queue_remove(2);
        evening.frame();
        assert!(evening.commands().contains(&"clear".to_owned()));
    }

    #[test]
    fn a_song_begins_where_it_takes_over() {
        let mut evening = Evening::ready();
        evening.test.app.position = 175.0;
        evening.say(AudioEv::Entered { track_id: 3 });
        evening.discord.try_iter().for_each(drop);
        evening.takes_over(3, 16.0, 21.5);
        let app = &mut evening.test.app;
        assert_eq!((app.position, app.cfg.last_position), (21.5, 21.5));
        assert!((app.cover_flood_secs - 6.4).abs() < 0.01, "the cover takes the rest of the overlap: {}", app.cover_flood_secs);
        let told: Vec<f64> = evening.discord.try_iter().filter_map(|cmd| if let DiscordCmd::SetPlaying { position, .. } = cmd { Some(position) } else { None }).collect();
        assert_eq!(told, [21.5]);
        evening.test.app.info_for = Some(3);
        evening.sing(3, &[(0.0, "first"), (20.0, "second"), (30.0, "third")]);
        let app = &mut evening.test.app;
        let lines = crate::lyrics::build(app.tidal_lyrics.as_ref().unwrap(), 200.0);
        let place = app.heard_position();
        assert_eq!(crate::lyrics::active_line(&lines, place), Some(1), "at {place}");
    }

    #[test]
    fn a_song_is_shown_at_the_speed_it_came_in_with() {
        let mut evening = Evening::ready();
        evening.test.app.mixing.shape_arrived(3, Some(slow()));
        evening.frame();
        evening.test.app.position = 175.0;
        evening.say(AudioEv::Entered { track_id: 3 });
        assert_eq!(evening.test.app.mixing.speed(175.0), 1.0, "the current one runs as it did");
        evening.takes_over(3, 16.0, 9.98);
        let speed = |evening: &Evening, place| evening.test.app.mixing.speed(place);
        assert!((speed(&evening, 9.98) - 1.04).abs() < 1e-9, "{}", speed(&evening, 9.98));
        let on_the_way = speed(&evening, 25.0);
        assert!((1.005..1.035).contains(&on_the_way), "{on_the_way}");
        assert_eq!(speed(&evening, 60.0), 1.0);
        evening.test.app.seek(5.0);
        assert_eq!(speed(&evening, 5.0), 1.0, "a seek ends it");
    }

    #[test]
    fn the_desktop_and_discord_hear_where_a_song_is_when_it_has_its_own_tempo_again() {
        for (what, next, expected) in [("another tempo", slow(), 1), ("the same tempo", shape(200.0), 0)] {
            let mut evening = Evening::ready();
            evening.test.app.mixing.shape_arrived(3, Some(next));
            evening.frame();
            evening.test.app.position = 175.0;
            evening.say(AudioEv::Entered { track_id: 3 });
            evening.takes_over(3, 16.0, 9.98);
            evening.discord.try_iter().for_each(drop);
            let at = |evening: &mut Evening, position| {
                evening.say(AudioEv::Progress { position, duration: 200.0 });
                evening.test.app.system.playback().unwrap().1
            };
            assert_eq!(at(&mut evening, 10.2), 9.98, "{what}: so small a difference is left out");
            assert_eq!(at(&mut evening, 10.5), if expected == 1 { 10.5 } else { 9.98 }, "{what}");
            // the pace makes no difference here: every report is a jump
            let settled = |evening: &Evening| evening.discord.try_iter().filter_map(|cmd| if let DiscordCmd::Settled { position } = cmd { Some(position) } else { None }).collect::<Vec<_>>();
            for position in 11..60 {
                at(&mut evening, position.into());
            }
            let told = settled(&evening);
            assert_eq!((told.len(), evening.test.app.system.announced.len()), (expected, expected), "{what}");
            assert_eq!(told, evening.test.app.system.announced, "{what}");
            assert!(told.iter().all(|place| evening.test.app.mixing.speed(*place) == 1.0), "{what}");
            let before = at(&mut evening, 61.0);
            assert_eq!(at(&mut evening, 61.5), before, "{what}: the limit is the old one again");
        }

        let mut evening = Evening::ready();
        evening.test.app.mixing.shape_arrived(3, Some(slow()));
        evening.frame();
        evening.test.app.position = 175.0;
        evening.say(AudioEv::Entered { track_id: 3 });
        evening.takes_over(3, 16.0, 9.98);
        evening.test.app.seek(60.0);
        evening.say(AudioEv::Progress { position: 61.0, duration: 200.0 });
        assert!(evening.test.app.system.announced.is_empty(), "the seek has told it already");
    }

    /// Clicks on `label` in the settings, which may have to be scrolled there first.
    #[track_caller]
    fn choose(test: &mut TestApp, label: &str) -> Drawn {
        let middle = (test.window / 2.0).to_pos2();
        for _ in 0..60 {
            let drawn = test.frame(vec![Event::PointerMoved(middle)]);
            let area = Rect::from_min_size(Pos2::ZERO, test.window).shrink(60.0);
            if let Some(place) = drawn.texts(label).first().filter(|place| area.contains_rect(**place)) {
                test.click(place.center());
                return test.frame(vec![]);
            }
            test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -60.0), modifiers: Modifiers::NONE }]);
        }
        panic!("there is no \"{label}\" at {:?}", test.window);
    }

    #[test]
    fn mix_can_be_chosen_in_the_settings() {
        for theme in [crate::theme::files::GLASS, crate::theme::files::FLOOD] {
            for window in [vec2(1440.0, 900.0), vec2(960.0, 600.0), vec2(700.0, 500.0)] {
                let mut test = TestApp::new(window);
                test.app.cfg.theme = theme.into();
                let (audio, asked, _said) = Audio::watched();
                test.app.audio = audio;
                (test.app.settings_open, test.app.settings_tab) = (true, crate::app::SettingsTab::Playback);
                test.frame(vec![]);
                for (label, mode, help) in [
                    ("Mix", TransitionMode::Mix, "Songs change like in a DJ set: on the beat where the tempo allows it. Quiet endings may be cut short, and both songs play at one sample rate. To find the beat, Oxytide loads a small version of the current and the next song (about 3 MB each). With Data saver, only downloaded songs are mixed and the others crossfade."),
                    ("Crossfade", TransitionMode::Crossfade, "The last seconds of a song fade into the next one. Mix can also be switched on for single playlists, on their page."),
                    ("Gapless", TransitionMode::Off, "The next song starts without a pause as soon as the current one ends. Mix can also be switched on for single playlists, on their page."),
                ] {
                    let drawn = choose(&mut test, label);
                    assert_eq!(test.app.cfg.transition().mode, mode, "{theme}, {window}");
                    let told: Vec<_> = asked.try_iter().filter_map(|cmd| if let AudioCmd::SetTransition(told) = cmd { Some(told.mode) } else { None }).collect();
                    assert_eq!(told, [mode], "{theme}, {window}");
                    assert!(!drawn.containing(help).is_empty(), "{theme}, {window}, {label}");
                    let down = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -200.0), modifiers: Modifiers::NONE };
                    test.frame(vec![down]);
                    let drawn = (0..10).map(|_| test.frame(vec![])).last().unwrap();
                    let slider = [("Mix", "How long two songs overlap where Mix finds no beat."), ("Crossfade", "How long the two songs overlap.")];
                    for (of, text) in slider {
                        assert_eq!(!drawn.containing(text).is_empty(), label == of, "{theme}, {window}, {label}: {text}");
                    }
                    let up = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, 5000.0), modifiers: Modifiers::NONE };
                    test.frame(vec![up]);
                    (0..10).for_each(|_| drop(test.frame(vec![])));
                }
            }
        }
    }

    #[test]
    fn the_length_can_be_set_as_soon_as_a_playlist_is_mixed() {
        let text = "In playlists with Mix: how long two songs overlap where it finds no beat.";
        for theme in [crate::theme::files::GLASS, crate::theme::files::FLOOD] {
            for lists in [vec![], vec!["Morning".to_owned()]] {
                let is_mixed = !lists.is_empty();
                let mut test = TestApp::new(vec2(960.0, 600.0));
                (test.app.cfg.theme, test.app.cfg.mix_lists) = (theme.into(), lists);
                (test.app.settings_open, test.app.settings_tab) = (true, crate::app::SettingsTab::Playback);
                let middle = (test.window / 2.0).to_pos2();
                let is_shown = (0..60).any(|_| {
                    let down = Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, -60.0), modifiers: Modifiers::NONE };
                    !test.frame(vec![Event::PointerMoved(middle), down]).containing(text).is_empty()
                });
                assert_eq!(is_shown, is_mixed, "{theme}");
            }
        }
    }

    #[test]
    fn without_mix_the_engine_hears_what_it_always_heard() {
        for mode in [TransitionMode::Off, TransitionMode::Crossfade] {
            let mut evening = Evening::new(mode);
            evening.asked.try_iter().for_each(drop);
            // as if Mix had been on before
            (1..=4).for_each(|id| evening.know(id));
            evening.preload();
            let progress = |at: f64| AudioEv::Progress { position: at, duration: 200.0 };
            (100..200).step_by(5).for_each(|at| evening.say(progress(f64::from(at))));
            evening.takes_over(3, 6.0, 0.0);
            assert_eq!(evening.test.app.cover_flood_secs, 6.0);
            (0..10).for_each(|at| evening.say(progress(f64::from(at))));
            evening.preload();
            evening.test.app.seek(150.0);
            evening.frame();
            let all: Vec<String> = evening.asked.try_iter().map(|cmd| match cmd {
                AudioCmd::Preload { track, follow, .. } => format!("preload {}, {}", track.id, name(follow)),
                AudioCmd::Seek(to) => format!("seek {to}"),
                _ => "another".into(),
            }).collect();
            assert_eq!(all, ["preload 3, as set", "preload 4, as set", "seek 150"], "{mode:?}");
            assert_eq!(evening.requests(), ["stream 3", "stream 4"], "{mode:?}");
        }
    }

    /// Everything that the engine, TIDAL and Discord are told.
    fn all_told(evening: &mut Evening, told: &mut Vec<String>) {
        told.extend(evening.asked.try_iter().map(|cmd| match cmd {
            AudioCmd::Load { track, play, start_at, .. } => format!("load {}, {play}, {start_at}", track.id),
            AudioCmd::Preload { track, follow, .. } => format!("preload {}, {}", track.id, name(follow)),
            AudioCmd::Refollow { track_id, follow } => format!("refollow {track_id}, {}", name(follow)),
            AudioCmd::SetTransition(to) => format!("transition {:?} {}", to.mode, to.seconds),
            AudioCmd::Seek(to) => format!("seek {to}"),
            AudioCmd::Toggle => "toggle".into(),
            AudioCmd::Halt => "halt".into(),
            AudioCmd::ClearPreload => "clear".into(),
            _ => "another command".into(),
        }));
        told.extend(std::iter::from_fn(|| evening.test.commands.try_recv().ok()).filter_map(|cmd| match cmd {
            Cmd::ResolveTrack { track_id, preload, .. } => Some(format!("stream {track_id}, {preload}")),
            Cmd::ResolveEnvelope { track_id } => Some(format!("waveform {track_id}")),
            Cmd::LoadTrackInfo { track_id } => Some(format!("lyrics {track_id}")),
            Cmd::AlbumInfo { id } => Some(format!("album {id}")),
            Cmd::ArtistPicture { id } => Some(format!("artist {id}")),
            Cmd::Image(_) => None,
            _ => Some("another request".into()),
        }));
        told.extend(evening.discord.try_iter().map(|cmd| match cmd {
            DiscordCmd::SetPlaying { playing, position } => format!("discord {playing} {position}"),
            DiscordCmd::Hold(is_held) => format!("discord holds {is_held}"),
            DiscordCmd::SetTrack { url, .. } => format!("discord {url}"),
            _ => "discord another".into(),
        }));
    }

    #[test]
    fn a_whole_song_without_a_transition_of_ones_own() {
        // written down before there were any
        const PLAIN: [&str; 13] = [
            "stream 3, true", "preload 3, as set", "artist 13", "album 23", "stream 4, true", "discord holds true", "discord true 9",
            "preload 4, as set", "seek 60", "discord another", "toggle", "another request", "discord false 60",
        ];
        const MIXED: [&str; 17] = [
            "transition Mix 6", "stream 3, true", "preload 3, Rise at 174", "lyrics 2", "lyrics 3", "artist 13", "album 23", "stream 4, true", "lyrics 4",
            "discord holds true", "discord true 9", "preload 4, Rise at 174", "seek 60", "discord another", "toggle", "another request", "discord false 60",
        ];
        let cases = [
            (TransitionMode::Off, PLAIN.to_vec()),
            (TransitionMode::Crossfade, [&["transition Crossfade 6"], &PLAIN[..]].concat()),
            (TransitionMode::Mix, MIXED.to_vec()),
        ];
        for (mode, expected) in cases {
            let mut evening = Evening::new(mode);
            evening.test.app.playing_from = Some("Morning".into());
            // their page is open too
            evening.test.open_songs(40);
            let mut told = Vec::new();
            all_told(&mut evening, &mut told);
            (1..=4).for_each(|id| evening.know(id));
            [2, 3].into_iter().for_each(|id| evening.fail(id));
            evening.preload();
            for at in 100..175 {
                evening.say(AudioEv::Progress { position: f64::from(at), duration: 200.0 });
                all_told(&mut evening, &mut told);
            }
            evening.say(AudioEv::Entered { track_id: 3 });
            evening.takes_over(3, 6.0, 9.0);
            for at in 9..40 {
                evening.say(AudioEv::Progress { position: f64::from(at), duration: 200.0 });
                all_told(&mut evening, &mut told);
            }
            evening.preload();
            evening.test.app.seek(60.0);
            evening.frame();
            all_told(&mut evening, &mut told);
            evening.say(AudioEv::Paused(true));
            evening.test.app.toggle_play();
            evening.frame();
            all_told(&mut evening, &mut told);
            assert_eq!(told, expected, "{mode:?}");
        }
    }

    const BY_HAND: Mix = Mix {
        kind: Kind::Fade,
        leave: 120.0,
        length: 8.0,
        takeover: 0.5,
        old: Voice { volume: Curve::flat(1.0), bass: Curve::flat(1.0), filter: Curve::flat(0.0) },
        new: Voice { volume: Curve::flat(1.0), bass: Curve::flat(1.0), filter: Curve::flat(0.0) },
        repeat: None,
        enter: 4.0,
        tempo: Tempo::SAME,
    };

    fn own(list: &str, (old, new): (u64, u64), leave: f64) -> Own {
        Own { list: list.into(), old, new, old_seconds: 200.0, new_seconds: 200.0, bars: 4, has_own_curves: false, mix: Mix { leave, ..BY_HAND } }
    }

    /// As [`Evening::ready`], and "Morning" plays, in which the user has made the transition from 2 to 3.
    fn by_hand() -> Evening {
        let mut evening = Evening::ready();
        evening.test.app.playing_from = Some("Morning".into());
        assert!(evening.test.app.mixing.mixes().put(own("Morning", (2, 3), 120.0)));
        evening
    }

    #[test]
    fn a_transition_of_ones_own_comes_before_the_automatic_one() {
        type Case = (&'static str, fn(&mut App), &'static str);
        let cases: [Case; 13] = [
            ("made by hand", |_| (), "Fade at 120"),
            ("the setting is Crossfade", |app| app.cfg.set_transition(TransitionMode::Crossfade), "as set"),
            ("the setting is Gapless", |app| app.cfg.set_transition(TransitionMode::Off), "as set"),
            ("only the list is mixed", |app| {
                app.cfg.set_transition(TransitionMode::Crossfade);
                app.cfg.set_mixes("Morning", true);
            }, "Fade at 120"),
            ("another list plays", |app| app.playing_from = Some("Evening".into()), "Rise at 174"),
            ("no list plays", |app| app.playing_from = None, "Rise at 174"),
            ("the new song is 3 s longer now", |app| app.mixing.shape_arrived(3, Some(shape(203.0))), "Rise at 174"),
            ("the old song is 3 s longer now", |app| app.mixing.shape_arrived(2, Some(shape(203.0))), "Rise at 176"),
            ("shuffled, and the two in a row", |app| (app.cfg.shuffle, app.shuffle_order, app.shuffle_pos) = (true, vec![3, 1, 2, 0], 1), "Fade at 120"),
            ("an album in its order", |app| [(2, 7), (3, 8)].map(|(id, number)| on_album(app, id, 5, number)).into_iter().collect(), "Fade at 120"),
            ("without any shape", |app| app.mixing.shapes = Some(Shapes::load()), "Fade at 120"),
            ("without any shape, with Data saver", |app| {
                app.mixing.shapes = Some(Shapes::load());
                app.cfg.stream_quality = StreamQuality::Low;
            }, "Fade at 120"),
            ("the one song still glides", |app| app.mixing.came_in = Some(Mix { leave: 0.0, enter: 0.0, tempo: Tempo { speed: 1.05, hold: 100.0, glide: 30.0 }, ..BY_HAND }), "as set"),
        ];
        for (what, change, expected) in cases {
            let mut evening = by_hand();
            change(&mut evening.test.app);
            assert_eq!(evening.follow(), expected, "{what}");
        }

        let mut evening = by_hand();
        evening.test.app.join_silent_jam();
        assert_ne!(evening.follow(), "Fade at 120", "a jam");
        assert!(!evening.test.app.edits_transitions("Morning"));
    }

    #[test]
    fn the_same_song_twice_in_a_row_stays_gapless() {
        let mut evening = by_hand();
        evening.test.app.mixing.mixes().put(own("Morning", (2, 2), 120.0));
        (evening.test.app.queue, evening.test.app.queue_index, evening.test.app.cfg.repeat) = (vec![song(2)], 0, RepeatMode::All);
        assert_eq!(evening.follow(), "gapless");
    }

    #[test]
    fn the_liked_songs_belong_to_an_account() {
        let mut evening = Evening::ready();
        (evening.test.app.cfg.user_id, evening.test.app.playing_from) = (Some(7), Some(LIKED_UUID.into()));
        evening.test.app.mixing.mixes().put(own("liked:7", (2, 3), 120.0));
        assert_eq!(evening.follow(), "Fade at 120");
        evening.test.app.cfg.user_id = Some(8);
        assert_eq!(evening.follow(), "Rise at 174");
        assert!(evening.test.app.mixing.notes("liked:8").own.is_empty());
        assert_eq!(evening.test.app.mixing.notes("liked:7").own.len(), 1);
    }

    #[test]
    fn a_transition_of_ones_own_stands_ten_seconds_before_it() {
        for (leave, expected) in [(112.0, vec!["refollow 3, Fade at 112"]), (109.0, vec![])] {
            let mut evening = Evening::ready();
            evening.test.app.playing_from = Some("Morning".into());
            evening.frame();
            assert!(evening.commands().is_empty());
            // the song is at 100 s
            evening.test.app.mixing.mixes().put(own("Morning", (2, 3), leave));
            (0..5).for_each(|_| evening.frame());
            assert_eq!(evening.commands(), expected, "{leave}");
            assert!(evening.requests().is_empty(), "{leave}");
        }
        // taken back
        let mut evening = by_hand();
        evening.frame();
        assert_eq!(evening.commands(), ["refollow 3, Fade at 120"]);
        evening.test.app.mixing.mixes().remove("Morning", 2, 3);
        (0..5).for_each(|_| evening.frame());
        assert_eq!(evening.commands(), ["refollow 3, Rise at 174"]);
    }

    #[test]
    fn a_corrected_first_beat_moves_the_bars_for_every_reader() {
        let mut evening = Evening::ready();
        let first = |evening: &Evening| evening.test.app.mixing.shape(2).unwrap().grid.unwrap().first;
        assert_eq!(first(&evening), 0.02);
        let news = evening.follow();
        evening.test.app.mixing.mixes().set_first_beat(FirstBeat { song: 2, first: 0.52, beat: 0.5 });
        assert!((first(&evening) - 0.52).abs() < 1e-9);
        let Follow::Mix(mix) = evening.test.app.follow() else { panic!("not {news}") };
        let bars = (mix.leave - 0.52) / 2.0;
        assert!((bars - bars.round()).abs() < 0.01, "it leaves at {}", mix.leave);
    }
}
