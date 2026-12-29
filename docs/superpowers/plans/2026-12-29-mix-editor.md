# Mix, the Editor: Implementation Plan

**Goal:** On the page of a playlist of one's own, a button between two songs opens an editor for the
transition between them. What is made there is kept on the computer and played whenever the two songs
follow each other while that playlist plays.

**Architecture:** The editor works on a `Draft`, a plain value that turns two shapes and the user's choices
into the `Mix` that the engine already plays. A finished draft goes into `mixes.json` as seconds, so it
needs no analysis to be played. `App::follow` looks there before it asks for the automatic transition.
*Listen* is a command to the one engine: it sets the current and the next song aside, plays the pair, and
puts both back as a seek would. What it reports about the pair comes in an event of its own.

**Tech Stack:** Rust, egui 0.31, serde, the engine of the first part. No new crates.

**Spec:** `docs/superpowers/specs/2026-12-28-mix-design.md`. It is the authority; this plan is an argument
for how to get there. Its second pull request is built here. One sentence of it was changed, see below.

## Asked and answered

The user has taken the recommendation in each. Changing one later costs what the line says.

1. **May a transition made by hand leave out more than Mix does by itself (30 s at the end, 20 s at the
   beginning)?** Recommended: yes, up to half of each song. The limits guard against a wrong guess of the
   analysis, and here the user sees and hears what is cut. A song cut that short may then not count for
   scrobbling. If no: two numbers in task 1.
2. **Blend and Rise for two songs more than 8 % apart in tempo?** Recommended: not offered. They are greyed
   and say why. Fade, Drop and Echo stay. The stretch was built and heard for 8 %. If yes: one constant,
   and a new round of listening for artefacts.
3. **Do the liked songs get the editor?** Recommended: yes. They are the user's own list and already have
   the Mix switch. Playlists of others and TIDAL's mixes show tempo and key and get no editor, because
   their songs change without the user. If no: one condition in task 6.

## Decided where the spec is open

Each with its reason and what it costs if it is wrong.

1. **Listen uses the same engine and the same output.** A second output can fail where the device is opened
   without a sound server, and the engine already plays any `Mix`. The pair is decoded at the rate the
   output runs at, so the output is not opened again and the DAC keeps its rate. All the engine says about
   the pair comes as `AudioEv::Audition`, which only the editor reads: scrobbling, presence, MPRIS, the
   resume position, the lyrics and the queue never hear of it. Streams are the saved files, or addresses
   fetched like those of a next song, which never claims the right to stream. If another device plays,
   Listen says so and plays nothing. A song that plays is paused first, in the usual way, and is back at
   its place afterwards, paused. Play, pause, skip, seek, a media key or another song end the preview and
   then do what they always do. Closing the editor ends it, and so does an edit while it sounds. Closing
   the app needs nothing, because the resume position was never touched. Listen is off in a jam, and
   offline unless both songs are saved. Cost: the preview is resampled where the real transition may not
   be, and each end of a preview loads the paused song again from its place.
2. **Stored are seconds:** the whole `Mix` with its tempo and curves, the number of bars that was chosen,
   and the length of both songs. Seconds are what the user heard. A cleared shape cache, a new analysis or
   a corrected first beat do not move them. Beats are only used to draw and to snap. Each entry has
   `"v": 1`. An entry whose song is more than 1.5 s longer or shorter now is not used and stays in the
   file; the editor shows it as a start and says so. The first beat is stored as a time and the length of
   a beat. It is applied to a shape only if that shape's beat is within 1 % of it. Cost: a later, better
   analysis does not improve a transition made by hand.
3. **Used when** Mix holds for what plays (the setting or the playlist's switch), outside a jam, and
   `playing_from` is that playlist. With shuffle, a filter or another order: wherever the two follow each
   other. The same song twice in a list shares its transitions. It wins over the rule for album songs. A
   queue, a radio or another list has another `playing_from` and stays automatic. With Mix off it stays in
   the file, unused. It needs no shape and nothing fetched, so it plays with *Data saver* too. If the
   current song still glides back to its tempo at `leave`, the pair gets what the setting says, as in the
   first part. Cost: one transition for a pair that stands twice in a list in different company.
4. **Limits by hand:** the place lies in the second half of the old song and the first half of the new one
   (question 1). Tempo is changed by 8 % at most, half and double counted, and above that Blend and Rise
   are not offered (question 2). Fade matches the tempo where it fits and keeps both tempos where it does
   not. The singing is not looked at: the place is the user's. The rule for scrobbling stays.
5. **The button** takes no room: it is drawn over the seam between two rows and asked for clicks after
   both, so no row moves. It shows while a neighbouring row or the button itself is pointed at or has the
   keyboard, and always, in the accent colour, where a transition of one's own exists. It sits on the
   row's number (rows with text) or cover (rows with covers), 18 points wide with 28 x 24 to hit. The
   song's menu gets *Transition to the next song…*, which is the way in for touch. Rows out of view draw
   no button, and its id holds both songs. One's own is what `App::owns` says, and the liked songs
   (question 3). Cost: a button that is hard to find, which the pictures of task 6 will show.
6. **The editor is a dialog** like the settings, over the list. It is a short job on one pair that returns
   to the list, and it needs no place in a design. Its colours are `look()` and the inks of the timeline,
   so a theme colours it without a new key. Task 2 says how it fits small windows. Cost: it hides the
   list while it is open.
7. **Dragging** moves the song under a fixed overlap. Both waveforms share one axis of heard time, so
   beats that are matched stand above each other. A drag stops at the beats of that song, with Alt
   anywhere. Esc during a drag takes the drag back; otherwise it closes. Every way of closing keeps the
   changes, as *Done* does: losing minutes of work to a reflex is worse than a kept change that *Back to
   automatic* undoes. Task 2 has the scale and the keys.
8. **Tempo and key in the rows** come from the `Track` as TIDAL lists it, and the tempo of a kept shape
   wins. Nothing is fetched for a list. A song without either shows nothing. The key is written as on the
   Camelot wheel. Cost: if TIDAL's lists carry no tempo, only analysed songs show one (task 7 checks).
9. **The timeline keeps its axis** of whole songs end to end, which the playhead's glide of the first part
   relies on. It marks the transition that the engine was told: the parts left out are dim, the overlap
   has a line under it in both songs. Cost: no picture of two waveforms above each other outside the
   editor; that needs a new axis and is a task of its own.
10. **Clean-up:** a deleted playlist takes its transitions along. Sign-out keeps the file. The liked songs
    are keyed with the account's id, so another account does not get them. Clearing the cache leaves the
    file alone: it lies next to the settings. Nothing goes into `settings.json`. There is no limit on the
    number: each entry is made by hand and has about 700 bytes. The editor changes a draft in memory. The
    file is written once, on a thread of its own, when the editor closes or a transition is removed.

**Changed in the spec** (*The app and the display*): "Mix leaves out 50 s at most, so only songs shorter
than 100 s can miss it." now says that this holds for what Mix does by itself, and that a transition made
by hand can leave out up to half of a song, which may then not count. It follows from question 1.

**May be left out of a first version:** Ctrl+Z (*Back to automatic* stays), the playhead in the editor
while Listen plays. With the user's word, because the spec names them: changing single points of the
curves (the panes then only show them), and task 5.

## Tasks and order

| Task | What | Kind of work | Needs |
|------|------|--------------|-------|
| 1 | The draft of a transition, `Fade`, types that can be stored | open design | |
| 2 | The editor's window, with pictures for the user | open design | 1 |
| 3 | `mixes.json` | mechanical | 1 |
| 4 | Listen in the engine | concurrency | |
| 5 | The overlap on the timeline | integration | |
| 6 | The app: button, numbers, transitions of one's own, Listen, clean-up | integration | 2, 3, 4 |
| 7 | Test version with the user's account (team lead) | | 5, 6 |

Two worktrees. The first: 1, 2, then 6. The second: 4 at once, then 3 on top of task 1's commit, then 5.
Only 1, 2 and 6 wait for each other. Tasks 5 and 6 both touch `src/app/mixing.rs`; task 5 adds one
function at the end of `impl Mixing` and nothing else there. The pictures of task 2 go to the user while
3 to 5 are built.

## Global Constraints

- Without a transition of one's own, every sample, event and request is as before this branch, in every
  mode. With *Gapless* or *Crossfade* and Mix off for the list, a stored transition is not used.
- No transition in a jam, also none made by hand. Jams stay as they are, on the wire too.
- The output callback never allocates, frees, locks or touches files.
- A preview never reaches scrobbling, presence, MPRIS, the resume position, the lyrics or the queue, and
  never claims the right to stream.
- Tempo is changed by at most 8 %. Pitch is never changed.
- Nothing about transitions leaves the computer. `mixes.json` is written like the settings
  (`fsx::write_private`), never while a frame is drawn, never by a test without a path of its own, never
  in the demo. An entry that cannot be read stays in the file.
- No new crates, no change to `NativeOptions`, no new key in the theme format.
- Tests use generated sounds and made-up songs. No task contacts TIDAL or uses the user's account.
- An open editor that nobody touches asks for no redraw.
- Every task ends with the whole suite, the check without default features and clippy, all green, the
  output read.
- **Commits:** signed, one per task, subject as named. With the key locked a task ends with
  `git add -A && git write-tree`. Signing is never switched off.
- Rules for builders: `rules.md` of the first part, with this plan's name in it. Its rules for ids, sizes,
  redraws, comments, attribution and code that only a later task calls hold here.

## Review Focus

1. **The preview leaks.** An event of the pair moves the position, the song, a scrobble or the queue, or
   the song is not back as it was. Task 4 lists what may leave the engine, task 6 compares the app before
   and after.
2. **A stored transition is lost or changes.** Task 3 keeps entries it cannot read and survives a broken
   file. Task 6 plays an entry after the shapes are gone.
3. **Something changes for those who make no transition.** Task 6 compares the commands of a whole song
   with those from before the branch. The recorded output of the first part stays in the suite.
4. **Rows jump, or ids move.** Task 6 compares the rows with and without buttons, also scrolled.
5. **A draft that cannot be played.** Task 1 runs 20 000 generated pairs through random edits: every number
   is finite and inside the limits, and nothing panics.

### Task 1: The draft of a transition

**Kind of work:** open design, no interface. **Files:**
- Create: `src/transition/edit.rs`
- Modify: `src/transition.rs`, `src/transition/mix.rs` (the curves of a kind as functions that both use),
  `src/audio/mod.rs:626` (`patience`), and the tests that list every kind (`src/audio/output.rs:1294`,
  `src/beat.rs:1133`)

**Interfaces:**
- Consumes: `transition::{mix, Side, Mix, Voice, Curve, Tempo, Kind, Repeat}`, `beat::{Shape, Grid}`.
- Produces:

```rust
// src/transition.rs: Serialize and Deserialize for Tempo, Kind, Repeat, Voice and Mix
#[derive(Serialize, Deserialize)]
#[serde(try_from = "Vec<(f32, f32)>", into = "Vec<(f32, f32)>")]
pub struct Curve { /* as before */ }
impl Curve { pub fn points(&self) -> &[(f32, f32)]; }
pub enum Kind { Blend, Rise, Drop, Echo, Crossfade, /** A crossfade on the beat. */ Fade }

// src/transition/edit.rs
pub const LENGTHS: [u8; 4] = [2, 4, 8, 16];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deck { Old, New }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane { Volume, Bass, Filter }
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refused { NoBeat, /** In percent. */ TempoApart(f32), NoRoom }

/// `fallback`: the length set for the crossfade.
#[derive(Clone, Copy)]
pub struct Pair<'a> { pub old: Side<'a>, pub new: Side<'a>, pub fallback: f32 }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Draft {
    pub mix: Mix,
    /// Untouched: what `mix` chooses for the pair.
    pub is_auto: bool,
    pub bars: u8,
    pub has_own_curves: bool,
}
impl Draft {
    pub fn automatic(pair: &Pair) -> Self;
    pub fn kept(mix: Mix, bars: u8, has_own_curves: bool) -> Self;
    pub fn may(&self, pair: &Pair, kind: Kind) -> Result<(), Refused>;
    pub fn may_last(&self, pair: &Pair, bars: u8) -> bool;
    pub fn choose(&mut self, pair: &Pair, kind: Kind) -> Result<(), Refused>;
    pub fn last(&mut self, pair: &Pair, bars: u8) -> bool;
    /// Where the overlap ends in the old song, or which second of the new one is reached then.
    pub fn anchor(&self, deck: Deck) -> f64;
    /// Puts that place at `second`: on the nearest beat of the song, or right there if `is_free`.
    pub fn slide(&mut self, pair: &Pair, deck: Deck, second: f64, is_free: bool);
    pub fn step(&mut self, pair: &Pair, deck: Deck, beats: i32);
    pub fn curve(&self, deck: Deck, lane: Lane) -> Curve;
    pub fn set_point(&mut self, deck: Deck, lane: Lane, index: usize, point: (f32, f32));
    pub fn add_point(&mut self, deck: Deck, lane: Lane, point: (f32, f32)) -> bool;
    pub fn remove_point(&mut self, deck: Deck, lane: Lane, index: usize) -> bool;
}
/// The shape with a bar beginning on the beat nearest to `first`. Unchanged without a grid, or if its
/// beat is more than 1 % away from `beat`.
pub fn with_first(shape: Shape, first: f64, beat: f64) -> Shape;
/// "6B" for B flat major.
pub fn camelot(key: (u8, bool)) -> String;
```

**Decided:**
- A bar is 4 beats of the old song's grid, else of the new song's, else 2 s.
- The anchors are `mix.leave + mix.length` and `mix.enter + mix.tempo.passed(mix.length)`. A kind or a
  length builds the overlap backwards from them. `slide` and `step` move one anchor and keep the length.
- Kinds by hand. Curves, takeover and repeat are those of the first part's tables; Fade has the curves of
  Crossfade and takes over at 0.5.

| Kind | Needs | Length | Tempo |
|---|---|---|---|
| Fade | room | bars | matched if both have a grid and fit, else `SAME` |
| Blend, Rise | both grids, tempo within 8 % (own, half or double) | bars | matched |
| Drop | a grid in the old song | bars | `SAME` |
| Echo | room | 0 | `SAME` |

  Matched: `speed` is new beat / old beat after half or double, `hold` the length, `glide` 32 beats of the
  new song. `STEADY` is not asked for: the user sees the beats.
- Limits: `leave` at least half of the old song and at least 2 s, the overlap ends inside it; `enter` at
  least 0, the new song's anchor at most half of it. The two halves are constants, `LEAVE_FROM` and
  `ENTER_TO`. A kind or length without room changes nothing and says `NoRoom` or `false`. A slide stops
  at the last beat inside the limit. An automatic mix may lie outside of them in a short song; it stays as
  it is until the first `slide`, `step`, `choose` or `last`.
- The first change of an automatic draft keeps its kind and takes the nearest of `LENGTHS`. An automatic
  Crossfade that is only slid keeps its length in seconds; `last` makes it a Fade.
- Points: places stay in order and between 0 and 1. Values stay in the lane's range (volume 0 to 2, bass 0
  to 1, filter -1 to 1). A curve keeps at least one point and has at most six. A changed point sets
  `has_own_curves`; the kind stays, because the engine goes by it. `choose` clears it.
- `patience` in the engine treats Fade like Blend and Rise if its tempo is not `SAME`.

- [ ] **Step 1: Tests for the stored types.** The automatic `Mix` of each kind goes to JSON and comes back
  equal. `"Fade"` is read. A curve of seven points, of `[[0, "x"]]` or with `null` fails. `Curve::points`
  gives what `Curve::new` took.
- [ ] **Step 2: Tests for the draft**, with shapes made like those in `mix.rs`:
  - `Draft::automatic(&pair).mix` equals `mix(pair.old, pair.new, pair.fallback)`, and `is_auto`.
  - 120 into 126 BPM, Blend, Rise and Fade at each of `LENGTHS`: beats of both songs lie on each other at
    the start, the middle and the end within 1 ms. `choose` and `last` leave both anchors where they were.
  - `may`: 120 and 131 give `TempoApart` of 9.2 ± 0.1 for Blend and Rise, and Fade is allowed with
    `Tempo::SAME`. 172 and 88 fit as half. A song without a grid gives `NoBeat` for Blend, Rise, and for
    Drop if it is the old one. 16 bars in a song of 40 s give `NoRoom`.
  - `slide` to 3.3 beats later lands 3 beats later within 1 µs, with `is_free` exactly there. Past a limit
    it stops on the last beat inside. `step(1)` and `step(-4)` move by a beat and a bar. Without a grid a
    slide moves freely.
  - The first `slide` clears `is_auto`. `set_point` sets `has_own_curves` and keeps `mix.kind`. A seventh
    point and the removal of the last are refused. A point cannot pass its neighbour.
  - 20 000 pairs from a seeded generator, also with tiny, reversed, infinite and NaN values, each with 30
    random edits: every number of the `Mix` is finite, the limits hold, `leave + length` lies in the old
    song and `enter + tempo.passed(length)` in the new one.
  - `with_first`: one beat later moves the bars by one beat and leaves `first` inside the first bar. A beat
    1.2 % off and a shape without a grid come back unchanged.
  - `camelot`: `(10, false)` is "6B", `(7, true)` "6A", `(0, false)` "8B", `(9, true)` "8A".
- [ ] **Step 3:** See them fail, implement, see them pass. The tests of `mix.rs` and the mixer stay green.
- [ ] **Step 4:** Suite. Commit `feat(player): a transition that can be changed by hand`.

### Task 2: The editor's window, with pictures for the user

**Kind of work:** open design, interface. **Files:**
- Create: `src/app/mix_view.rs`
- Modify: `src/app.rs` (field `mix_editor`, the call beside `settings_modal`, the order of Esc, the hook
  `OXYTIDE_SHOT_MIX`), `src/app/mixing.rs` (`Mixing::shape`), `src/app/pieces/timeline.rs` (`Inks::bars`
  and `Inks::sung` become `pub`), `src/demo.rs`

**Interfaces:**
- Consumes: `transition::edit::*`, `Envelope::level`, `pieces::timeline::Inks`, `ui::toggle_button`,
  `demo::envelope`.
- Produces:

```rust
// src/app/mix_view.rs
pub struct MixEditor { pub list: String, pub old: Track, pub new: Track, /* draft, undo, drag, fold */ }
/// What the window asks of the app. Task 6 carries it out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EditorAsk { Listen, Stop, Automatic, FirstBeat(Deck), Closed }
impl MixEditor {
    /// `None` until both shapes are there.
    pub fn draft(&self) -> Option<Draft>;
    pub fn set_listening(&mut self, at: Option<(Option<f64>, Option<f64>)>);
}
impl App {
    pub(super) fn open_mix_editor(&mut self, list: &str, old: &Track, new: &Track);
    pub(super) fn mix_editor_modal(&mut self, ctx: &egui::Context) -> Option<EditorAsk>;
}
// src/app/mixing.rs
impl Mixing { pub fn shape(&self, song: u64) -> Option<Shape>; }
// src/demo.rs: tempo and key for the made-up songs, and
pub fn shape(song: u64, seconds: f64) -> Option<Shape>;
```

**Decided:**
- `egui::Modal`, framed like the settings. Width `(screen.x - 120).clamp(560, 980)`, at most the screen.
- From top to bottom: the old song's line (title, artist, tempo, key, *First beat*), its waveform, the new
  song's waveform, its line, the kinds (*Auto Fade Blend Rise Drop Echo*), *Length 2 4 8 16 bars*, the
  panes *Volume*, *Bass*, *Filter*, the note, then *Listen*, *Back to automatic*, *Done*.
- Waveforms are 56 points high, 34 below 430 points of window height. There the panes fold behind
  *Curves*. The rest scrolls if it must; the last row of buttons never scrolls away.
- The scale is `width / (length + 24 s)`, kept so that a beat of the old song is 6 to 28 points wide. The
  old song's second `t` is drawn at `(t - leave)` on the axis, the new song's second `u` at
  `tempo.heard(u - enter)`. Beats are thin lines, first beats of bars stronger. The overlap is tinted.
  What is left out is dim.
- A drag on a waveform calls `Draft::slide` with the second under the grab and Alt as `is_free`. Esc
  during a drag puts back the draft from before it. Esc otherwise, a click beside the window and *Done*
  answer `EditorAsk::Closed`.
- Keys: Tab reaches the waveforms, kinds, lengths and buttons. On a waveform, left and right step by a
  beat, with Shift by a bar. Space answers `Listen` or `Stop` and does not reach the player. Ctrl+Z takes
  back one gesture, 50 at most.
- A pane draws the curve of both songs. A point is dragged; a double click on a line adds one; a right
  click or Delete removes it.
- A kind that `may` refuses is greyed. Its hint: "The tempos are 9 % apart. Blend needs 8 % or less.",
  "This song has no steady beat." or "There is no room for this here."
- The note: "Kept on this computer. TIDAL has no place for transitions, so others do not hear them."
- Until both shapes are there: "Finding the beat of both songs…", and only *Done* works. In the silent
  demo the shapes are `demo::shape`.
- In this task *Listen*, *Back to automatic* and *First beat* only answer, and nothing is stored.
  `OXYTIDE_SHOT_MIX=<n>` opens the editor for row `n` and the one after it of the opened playlist.

- [ ] **Step 1: Tests** with `TestApp`:
  - The editor shows both titles, the six kinds, the four lengths, the three buttons, the note, and
    "111 BPM" and "6B" for a made-up song. In Flood, Glass, Board and each design of `odd_designs.rs`, at
    1440x900, 700x500 and 480x300, every text lies inside the screen, and *Done* does too.
  - A drag of the old waveform by 3.3 beats moves `anchor(Deck::Old)` by 3 beats; with Alt by the exact
    seconds. Esc during the drag: the draft is the one from before, the editor is open. Esc again closes.
  - A click on greyed *Blend* (120 and 131 BPM) changes nothing, and the hint names 9 %.
  - Right, then Shift+left on the focused waveform: one beat later, then a bar earlier. Two gestures, then
    Ctrl+Z: the draft after the first.
  - Space answers `EditorAsk::Listen`, and the engine gets no command (`Audio::watched`). A click inside
    the editor does not reach the row under it.
  - Ten frames without input ask for no redraw. Without shapes: the waiting text, and a drag changes
    nothing.
- [ ] **Step 2:** See them fail, implement, see them pass.
- [ ] **Step 3: Pictures** through the headless script: Flood and Glass at 1440x900 and at 700x500, and
  Flood at 480x300. Each is looked at by the builder and handed to the team lead for the user. What the
  user dislikes is changed here, before task 6.
- [ ] **Step 4:** Suite. Commit `feat(app): an editor for the transition between two songs`.

### Task 3: `mixes.json`

**Kind of work:** mechanical. **Files:** Create `src/transition/own.rs`. Modify `src/transition.rs`.

**Interfaces:**
- Consumes: `Mix` with serde (task 1), `fsx::write_private`.
- Produces:

```rust
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Own {
    pub list: String, pub old: u64, pub new: u64,
    pub old_seconds: f64, pub new_seconds: f64,
    pub bars: u8, pub has_own_curves: bool, pub mix: Mix,
}
/// Whether it is for songs of these lengths, within 1.5 s.
impl Own { pub fn fits(&self, old_seconds: f64, new_seconds: f64) -> bool; }
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FirstBeat { pub song: u64, pub first: f64, pub beat: f64 }

pub struct Mixes;
impl Mixes {
    pub fn load() -> Self;                              // "mixes.json" next to the settings
    pub fn load_from(path: &Path) -> Self;
    pub fn get(&self, list: &str, old: u64, new: u64) -> Option<&Own>;
    pub fn put(&mut self, own: Own);
    pub fn remove(&mut self, list: &str, old: u64, new: u64) -> bool;
    pub fn forget_list(&mut self, list: &str);
    pub fn first_beat(&self, song: u64) -> Option<FirstBeat>;
    pub fn set_first_beat(&mut self, beat: FirstBeat);
    /// Raised by every change.
    pub fn revision(&self) -> u64;
    /// Writes on a thread of its own if something has changed.
    pub fn write(&mut self);
    /// Ends with the file written, for the end of the app.
    pub fn save(&mut self);
}
```

**The file:**

```json
{ "transitions": [ { "v": 1, "list": "…", "old": 1, "new": 2, "old_seconds": 240.0, "new_seconds": 200.0,
                     "bars": 8, "has_own_curves": false, "mix": { "kind": "Blend", "leave": 210.0, "…": 0 } } ],
  "first_beats": [ { "v": 1, "song": 1, "first": 0.75, "beat": 0.5 } ] }
```

**Decided:**
- Entries are read one by one. One is not used if it does not parse, has another `v`, holds a number that
  is not finite, a negative time or length, a speed outside 0.9 to 1.1, or a curve value outside its lane's
  range (task 1; a filter goes down to -1). It is written back as it came, at its place. Keys of the file
  that nobody knows are written back too.
- A file that is no JSON is kept as `mixes.json.broken`, as the settings do it, and the store is empty.
- `load()` and the writes are guarded like `Settings::save`: not in tests, not in the demo. Tests use
  `load_from` with a path of their own.
- No file is made before the first change.

- [ ] **Step 1: Tests**
  - An `Own` of each kind and a `FirstBeat` come back equal after `save` and `load_from`. On Unix the file
    is readable for its owner only.
  - A mix whose filter runs from 0 to -1 is found after `load_from`. Entries with `"v": 2`, a string as
    `leave`, `leave` at -1, a speed of 3, seven points in a curve and an unknown kind: `get` does not find
    them. After a `put` of another pair and `save` the file still holds each as the same JSON
    value, and a key `"later"` beside `"transitions"` too.
  - A file with half a line: the store is empty, `mixes.json.broken` has the old bytes, and a `put` with
    `save` writes a file that loads.
  - Two `put`s for one pair keep one. `remove` answers whether there was one. `forget_list` takes only
    that list's. `set_first_beat` replaces the one of that song.
  - `fits`: 240.0 for 240.9 fits, for 243.0 not.
  - `write` twice in a row and then `save`: the file has the last state. Without a change nothing is
    written, and `revision` stays.
  - A folder without the file: an empty store, and no file after `save`.
- [ ] **Step 2:** See them fail, implement, see them pass.
- [ ] **Step 3:** Suite. Commit `feat(player): keep transitions of one's own on disk`.

### Task 4: Listen in the engine

**Kind of work:** concurrency. **Files:** Modify `src/audio/mod.rs`. Tests in `src/audio/mix_tests.rs`.

**Interfaces:**
- Consumes: the engine of the first part (`Engine::seek`, `Engine::fits`, `Follow::Mix`).
- Produces:

```rust
/// One of the two songs of a preview: the fields that `AudioCmd::Preload` has for a song.
pub struct Heard {
    pub source: Source, pub codec: Option<String>, pub track: Box<Track>,
    pub quality: String, pub loudness: Option<Loudness>,
}
AudioCmd::Audition { old: Heard, new: Heard, mix: Mix }
AudioCmd::EndAudition
AudioEv::Audition(Audition)
#[derive(Clone, Debug, PartialEq)]
pub enum Audition {
    /// Where the old song is, and the new one once it sounds.
    At { old: Option<f64>, new: Option<f64> },
    /// The song from before is back. `message`: why the preview could not play to its end.
    Over { message: Option<String> },
}
/// Seconds played before and after the overlap.
pub const AROUND: f64 = 8.0;
```

**Decided, as the contract:**
1. `Audition` pauses a song that plays and says `Paused(true)`, as `Pause` does. The engine remembers the
   current song and its place, the next song and how it follows, and the transition that is set. Then the
   old song plays from `max(mix.leave - AROUND, 0)` and the new one follows with `Follow::Mix(mix)`, in
   the mode Mix whatever is set.
2. With an output open, both songs are decoded at its rate and it is not opened again. Without one it is
   opened as for any song.
3. Until the preview is over, the engine says nothing about the pair except `Audition`, `Envelope` and
   `Fed`. `At` comes every 200 ms.
4. It is over when the new song has been heard for `mix.length + AROUND` seconds, when a song ends before
   that, on `EndAudition`, or with a `message` when a stream fails or the mix does not fit the songs.
5. Then the pair is gone, and the engine does what a `Seek` to the remembered place does: the current song
   is there, paused and not announced again, and the next song is as `Engine::seek` leaves it. The
   transition that was set is set again. `Over` comes after that. If nothing was loaded before, nothing is
   loaded after.
6. Meanwhile `Preload`, `ClearPreload`, `Refollow` and `SetTransition` change what is remembered.
   `SetNormalize` and `SetVolume` also reach the pair. `ListDevices` answers. A second `Audition` takes
   the place of the first and keeps what is remembered. Every other command ends the preview as in 5 and
   is then carried out: `Toggle` plays the song from its place.
7. An output that fails ends it with a `message`, then `OutputFailed` as today.

- [ ] **Step 1: Tests** with the player of `mix_tests.rs`:
  - `a_preview_plays_the_pair_and_puts_the_song_back`: a song at 42 s with a next one queued. After
    `Audition`: `Paused(true)`, then only `Audition` events, last `Over { message: None }`. Then `Toggle`:
    `Paused(false)`, and `Progress` at 42 s ± 0.3 for the same song. Played to its end, the next song
    starts by itself with the follow it had.
  - `nothing_else_is_said_about_a_preview`: over a whole preview, one that fails and one that is ended,
    no `Started`, `Progress`, `Timing`, `Entered`, `Buffered`, `Ended`, `BrokeOff`, `Error` or
    `PreloadFailed` arrives between the first `Paused` and `Over`.
  - The first `At.old` is `leave - 8` ± 0.3, and `Over` comes when `At.new` has reached
    `enter + tempo.passed(length + 8)` ± 0.5; for an Echo of length 0 too. With `leave` at 3 s the old
    song begins at 0.
  - The output runs at 48 kHz and both songs are at 44.1 kHz: it is opened once in the whole test.
  - One case for each line of 6: `Pause` gives `Over`, then `Paused(true)`. `Seek(10.0)` gives `Over`,
    then `Progress` at 10. `Load` of a third song gives `Over`, then its `Started`. A `Preload` meanwhile
    is the next song afterwards. `SetTransition` to *Gapless* meanwhile holds afterwards.
  - Nothing was loaded: after `Over` no event comes, and `Toggle` does nothing. A song that was paused at
    10 s is paused at 10 s afterwards.
  - `Audition` during the overlap of a running mix: afterwards the current song is at its place and the
    next one follows without a gap, as after a seek there.
  - The new song's stream breaks off: `Over` with a message, and the song is back.
  - A second `Audition` during the first: one `Over`, the song is back once.
  - 50 seeded runs of random commands around previews: every slot comes back from the mixer exactly once,
    and at the end the engine has the song the last command asked for, or none.
  - The recorded output of *Gapless* and *Crossfade* from the first part is unchanged.
- [ ] **Step 2:** See them fail, implement, see them pass.
- [ ] **Step 3:** Suite. Commit `feat(player): play a transition as a preview and put the song back`.

### Task 5: The overlap on the timeline

**Kind of work:** integration. **Files:** Modify `src/app/pieces/timeline.rs` (`draw_songs`),
`src/app/mixing.rs` (one function at the end of `impl Mixing`).

**Interfaces:**
- Consumes: the fields `told` and `entered` of `Mixing`, `Tempo::passed`.
- Produces: `Mixing::joint(&self) -> Option<(u64, Mix)>`, the next song and the mix the engine has for it.

**Decided:**
- The axis is not touched. Of the current song, what lies after `leave + length` is drawn at a third of
  its ink; of the next song, what lies before `enter`. Under the overlap, in both songs
  (`leave` to `leave + length`, and `enter` to `enter + tempo.passed(length)`), runs a line of 2 points in
  the ink of sung words.
- Only for the song that `preload` names and a `Follow::Mix`. The marks go when the new song takes over.
- The marks ask for no redraw of their own.

- [ ] **Step 1: Tests** in the test module of the file:
  - With a mix told for the next song: the strips of the current song right of `leave + length` have a
    third of the alpha of those left of it, the same for the next song left of `enter`, and one strip of 2
    points lies under each overlap from its first to its last second.
  - Another mix for the same song moves the marks. After `Started` for the next song no mark is left.
  - `Follow::Gapless` and `AsSet` draw none: with *Crossfade* set, the strips of a frame are the same
    with and without the new code (a switch in the test turns the marks off).
- [ ] **Step 2:** See them fail, implement, see them pass. One picture of the detail view in Flood over a
  transition, looked at.
- [ ] **Step 3:** Suite. Commit `feat(app): show on the timeline where two songs overlap`.

### Task 6: The app: button, numbers, transitions of one's own, Listen, clean-up

**Kind of work:** integration. **Files:**
- Modify: `src/app.rs` (`open_playlist_view`, `track_row`, `track_menu`, `TrackAction`, `TrackCtx`,
  `handle_audio_events`, `Ev::Deleted`, `logout`, `finish`), `src/app/mixing.rs` (`follow`, `Basis`,
  `Mixing::shape`), `src/app/pieces/waveforms.rs`, `src/app/mix_view.rs`, `src/net.rs`, `README.md:35`

**Interfaces:**
- Consumes: `Draft`, `Pair`, `with_first`, `camelot` (1); `MixEditor`, `EditorAsk` (2); `Mixes`, `Own`,
  `FirstBeat` (3); `AudioCmd::{Audition, EndAudition}`, `AudioEv::Audition`, `Heard` (4).
- Produces:

```rust
// src/net.rs: an address as for a next song, without a claim
Cmd::ResolveAudition { track_id: u64 }
Ev::AuditionStream { track_id: u64, info: StreamInfo }
Ev::AuditionFailed { track_id: u64, message: String, is_elsewhere: bool }
// src/app/mixing.rs
impl App {
    /// The key of a list in `mixes.json`: its uuid, and for the liked songs "liked:<account id>".
    pub(super) fn list_key(&self, uuid: &str) -> String;
    /// Whether the songs of this list get the button: `owns` or the liked songs, it is mixed, no jam runs.
    pub(super) fn edits_transitions(&self, uuid: &str) -> bool;
    fn own_mix(&self, old: &Track, new: &Track) -> Option<Mix>;
}
```

**Decided:**
- **`follow`,** in this order: a jam is `Gapless`. The same song again is `Gapless`. `own_mix`, if the
  mode is Mix, `playing_from` is the list and `Own::fits` holds for the lengths (the shape's, else the
  track's). Then album songs in order, then the automatic choice. `first_follow` and the rule for a song
  that still glides hold for it too. `Basis` gets the revision of `Mixes` and the list.
- **Shapes:** `Mixing::shape` applies the song's `FirstBeat` with `with_first`. Every reader goes through
  it. `Mixes` is read when Mix first holds or an editor opens.
- **The pair of an open editor** comes first for the loader, with `Besides::Shape`, while one of the two
  lacks its shape or its whole waveform. Also with the timeline off, the window's player closed, *Data
  saver* on and nothing playing (`Waveforms::is_settled` asks for a current song today). Offline only for
  saved songs. If a song cannot be loaded the editor says "This song could not be loaded." and keeps
  *Done*.
- **The button and the menu entry** as in point 5 above, where `edits_transitions` holds and the two rows
  are different songs. `TrackAction::EditTransition { next: Box<Track> }`.
- **Tempo and key** in a row where the list is mixed, right of the artist: "111 · 6B", dim, and left out
  where the row is too narrow. The hint spells it out: "111 beats a minute, B flat major".
- **Listen:** off with its reason in a jam ("Not during a jam."), offline with an unsaved song ("Offline:
  both songs have to be saved for this."), and until the draft is there. Saved songs come from
  `downloads.local`, the others from `ResolveAudition`. With both there: `AudioCmd::Audition`, and
  `mixing.sought()`, because the engine puts the song back at its own tempo. `is_elsewhere`: "Another
  device is playing with this account." A change of the draft, `EditorAsk::Stop` and closing send
  `EndAudition`. `Audition::At` goes to `MixEditor::set_listening`. `Over` ends it there, shows a message
  as a toast, and calls `mixing.sought()` again.
- **Closing:** a draft that is not automatic is `put` with the lengths of both songs, then `write`. An
  automatic one removes an entry that was there. *Back to automatic* removes the entry and makes the draft
  automatic; the editor stays open.
- **First beat:** the bars of that song move one beat later, stored with `set_first_beat` and `write`.
- **Clean-up:** `Ev::Deleted` calls `forget_list` and `write`. `finish` calls `save`. `logout` keeps the
  file and closes the editor.
- **README:** one sentence after the one about Mix, in the words of the editor's note.

- [ ] **Step 1: Tests** with `TestApp` and the `Evening` of `mixing.rs`:
  - `follow`: an entry gives its `Mix`. Not in a jam, not with *Crossfade* and the list's switch off, not
    while another list plays, not if the song is 3 s longer now. With shuffle on and the two in a row, it
    does. For two album songs in order it wins. Without any shape it still does, also with *Data saver*.
  - An entry made 12 s before its `leave` sends one `Refollow`; made 9 s before, none.
  - With no entry the commands of a whole song equal those from before the branch, in all three modes.
  - The rows of a list of 40 songs have the same rectangles with the buttons as without, at the top and
    scrolled to row 25. A menu that is open on a row stays on its song while the list scrolls.
  - The button: shown for a pointed row, always for a pair with an entry, never on a playlist of somebody
    else, on one of TIDAL's mixes, between two rows of one song, in a jam or with Mix off. A click, and
    Enter on it, open the editor for the two songs. The menu entry does the same. In a filtered list it
    names the two rows that are shown.
  - Tempo and key: from the track; the shape's tempo wins; nothing for a song with neither; no request
    goes out for a list of 200 songs.
  - Opening the editor asks the loader for both songs, also with nothing playing and with *Data saver*;
    not for a song that has its shape and its waveform.
  - Listen sends `ResolveAudition` for the unsaved song only, then one `Audition` with the draft's mix.
    Between `Audition` and `Over`, with `At` events in between: `current`, `position`, `last_position`,
    the queue, the lyrics, what Discord, MPRIS and the scrobbler were told, and `/api/now` are the same.
  - A drag while it sounds sends `EndAudition`. Closing does too.
  - Close with a changed draft: `mixes.json` in the test's folder holds the pair. Open again: the same
    draft. *Back to automatic*: the entry is gone and the editor is open.
  - *First beat*: the grid that `Mixing::shape` gives is one beat later, and the next `follow` is planned
    with it.
  - A deleted playlist loses its entries and no other. After `logout` the file is as before. The liked
    songs of another account id find nothing.
- [ ] **Step 2:** See them fail, implement, see them pass.
- [ ] **Step 3: Pictures:** the playlist page with the button and the numbers in Flood, Glass and Board at
  1440x900 and 480x300, looked at.
- [ ] **Step 4:** Suite and `nix flake check -L`. Commit `feat(player): transitions of one's own`.

### Task 7: Test version with the user's account (team lead)

- [ ] A test version with a private copy of the settings, so that no `mixes.json` of the installed app is
  touched.
- [ ] Do TIDAL's playlists carry tempo and key in their rows? If not, the user is told that only analysed
  songs show a tempo.
- [ ] One transition of each kind by hand in a playlist of the user. *Listen* for each. Then the playlist
  plays over the same pairs: what is heard is what *Listen* played. Again with shuffle, after a restart,
  and after clearing the cache.
- [ ] *Listen* while a song of another sample rate plays: the output keeps its rate, the song is back
  paused at its place. Nothing of the preview appears at the scrobbling service, in the presence, in
  MPRIS or in the lyrics. A media key during it ends it.
- [ ] *Listen* while another device of the account plays: it is refused, and the other device plays on.
- [ ] CPU with the editor open and untouched against the list alone.
- [ ] The user makes and hears transitions of their own. What they dislike is changed before the pull
  request.
- [ ] Final review of the whole branch by somebody who has not built it, findings fixed in one pass. Signed
  commits, pull request. Merging only when the user says so.
