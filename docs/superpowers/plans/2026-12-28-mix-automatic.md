# Mix, Automatic Transitions: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A third choice next to *Gapless* and *Crossfade*, *Mix*, that picks the place, the length
and the kind of the transition from the two songs.

**Architecture:** The app decides, the engine plays. `src/beat.rs` turns the curves of the waveform
loader into a `Shape` for each song. `src/transition.rs` turns two shapes into a `Mix`: a plain value
with places, a tempo and curves. The app sends it with the next song. The decoder thread of that song
stretches it, and the mixer follows the curves. The old song stays the engine's current song until the
new one takes over.

**Tech Stack:** Rust, symphonia, rubato, rtrb and cpal as they are in the tree. No new crates.

**Spec:** `docs/superpowers/specs/2026-12-28-mix-design.md`, approved by the user. It is the authority;
this plan is an argument for how to get there. Only its first pull request is built here.

## Tasks, models and order

| Task | What | Model, effort | Needs |
|------|------|---------------|-------|
| 1 | Shared types, tempo and key of a track | sonnet, high | |
| 2 | `beat.rs`: the shape of a song | opus, high | 1 |
| 3 | `transition.rs`: which transition, and where | opus, high | 1, 2 |
| 4 | Stretching in the decoder thread | opus, high | 1 |
| 5 | The mixer plays a `Mix` | opus, high | 1 |
| 6 | The engine plans, hands over and seeks | opus, high | 4, 5 |
| 7 | The app: analysis, planning, setting, texts | opus, high | 3, 6 |
| 8 | 50 songs, test version, measurements | team lead | 7 |

Two worktrees after task 1: 2 and 3 in the first, 4, 5 and 6 in the second. They touch different
files, except `transition.rs`, which only task 3 changes after task 1. Both meet before task 7.

## Global Constraints

- With *Gapless* or *Crossfade* chosen, every sample, event and request is as before. `Gapless` stays
  the default. An old settings file loads, `"Automix"` still means *Crossfade*.
- No transition in a jam. Nothing about jams changes, their wire format included.
- The output callback never allocates, frees, locks or touches files. What it needs is `Copy` or is
  handed over ready and handed back through `MixEv::Done` or a sibling of it.
- At most 30 s are left out at the end of a song and 20 s at the beginning. Tempo is changed by at
  most 8 %. Pitch is never changed.
- With *Data saver* on nothing extra is fetched.
- Nothing about transitions leaves the computer.
- No new crates, no change to `NativeOptions`.
- Tests use generated sounds. No music goes into the repository. No task contacts TIDAL or uses the
  user's account; the two ignored live tests are run by the team lead.
- Code comments: none by default. English everywhere. No attribution to any tool.
- Every task ends with `~/.cache/scratch/suite.sh <worktree>`, all green, the output read.
- **Commits:** signed, one per task, subject as named. The signing key is locked while the user is
  away. Then a task ends with `git add -A && git write-tree`, and its report names the tree. Reviews
  read `git diff <tree before> <tree after>`. The team lead turns the trees into signed commits later.
  Signing is never switched off.
- Rules for builders: `.superpowers/sdd/2026-12-28-mix-automatic/rules.md` in the main checkout,
  written by the team lead from those of the last plan.

## Review Focus

1. **The wrong song reacts.** During the overlap two songs sound. A seek, a pause, a skip, a stream
   that breaks off, a removed output device or a changed queue must act on the song that is shown.
   Task 6 has a test for each.
2. **The position jumps or lies.** Lyrics, Discord, the resume position and scrobbling go by it. Task 4
   pins the place in the song for every frame, task 6 the report at the takeover, task 7 the app.
3. **A click.** Every curve, filter and echo begins and ends without a jump in the samples. Task 5
   measures the largest step between two samples.
4. **A wrong beat.** Songs without one, with a wrong tempo from TIDAL, very short ones, silence, a
   live recording that ends in applause. Tasks 2 and 3 have each as a case, and none may panic.
5. **Something changes for those who do not use Mix.** Task 6 compares the output of Gapless and
   Crossfade sample by sample with that of the commit before the branch.

---

### Task 1: Shared types, tempo and key of a track

**Files:**
- Modify: `src/transition.rs`, `src/model.rs:8`, `src/tidal.rs` (live test only), and the places
  that build a `Track` field by field (`src/demo.rs:150`, `src/import.rs:293`, `src/jam/session.rs:1691`)

**Interfaces, produced for all later tasks:**

```rust
// src/transition.rs
pub enum TransitionMode { Off, Crossfade, Mix }   // "Automix" stays an alias of Crossfade

/// Up to six points (place in the overlap 0‥1, value), with straight lines between them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Curve { points: [(f32, f32); 6], count: u8 }
impl Curve {
    pub const fn flat(value: f32) -> Self;
    /// The first six points; places are put in order, what is not a number becomes 0.
    pub fn new(points: &[(f32, f32)]) -> Self;
    pub fn at(&self, place: f32) -> f32;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Voice {
    /// Factor, 0‥2.
    pub volume: Curve,
    /// How much of what lies below 150 Hz is heard, 0‥1.
    pub bass: Curve,
    /// 0 is open. Above it a high-pass at `20 · 60^x` Hz, below it a low-pass at `17 500 · 50^x` Hz.
    pub filter: Curve,
}
impl Voice { pub const PLAIN: Self; }   // volume 1, bass 1, filter 0

/// How fast a song runs: at `speed` for `hold` seconds, then evenly back to 1 over `glide` seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tempo { pub speed: f64, pub hold: f64, pub glide: f64 }
impl Tempo {
    pub const SAME: Self;               // 1, 0, 0
    pub fn at(&self, heard: f64) -> f64;
    /// Seconds of the song that have passed after `heard` seconds.
    pub fn passed(&self, heard: f64) -> f64;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Blend, Rise, Drop, Echo, Crossfade }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Repeat { pub every: f64, pub level: f32 }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mix {
    pub kind: Kind,
    /// Second of the old song at which the new one begins to sound.
    pub leave: f64,
    /// Seconds both sound; 0 is a cut.
    pub length: f64,
    /// The place in the overlap, 0‥1, at which the new song takes over.
    pub takeover: f32,
    pub old: Voice,
    pub new: Voice,
    pub repeat: Option<Repeat>,
    /// Second of the new song with which it begins.
    pub enter: f64,
    pub tempo: Tempo,
}

/// What the engine does at the end of the current song.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Follow {
    /// What the setting says; with `TransitionMode::Mix`, the crossfade.
    #[default]
    AsSet,
    Gapless,
    Mix(Mix),
}

// src/model.rs, in Track; all three `#[serde(default, skip_serializing_if = "Option::is_none")]`
pub bpm: Option<f32>,
pub key: Option<String>,
pub key_scale: Option<String>,
```

- [ ] **Step 1: Tests for `Curve` and `Tempo`**

```rust
#[test]
fn a_curve_goes_straight_from_point_to_point() {
    let curve = Curve::new(&[(0.0, 1.0), (0.5, 1.0), (1.0, 0.0)]);
    assert_eq!([curve.at(-1.0), curve.at(0.25), curve.at(0.75), curve.at(2.0)], [1.0, 1.0, 0.5, 0.0]);
    assert_eq!(Curve::new(&[]).at(0.5), 0.0);
    assert!(Curve::new(&[(f32::NAN, 1.0), (0.5, f32::INFINITY)]).at(0.7).is_finite());
}

#[test]
fn a_tempo_goes_back_to_the_song_s_own() {
    let tempo = Tempo { speed: 1.08, hold: 10.0, glide: 20.0 };
    assert!((tempo.passed(10.0) - 10.8).abs() < 1e-9);
    assert!((tempo.passed(30.0) - (10.8 + 20.0 * 1.04)).abs() < 1e-9);
    assert!((tempo.passed(31.0) - tempo.passed(30.0) - 1.0).abs() < 1e-9);
    assert_eq!(Tempo::SAME.passed(7.5), 7.5);
}
```

- [ ] **Step 2: Tests for the track.** `{"id":1,"bpm":111,"key":"D","keyScale":"MAJOR"}` gives the
  three values; a track without them serialises to the same JSON as before the change; `"bpm": "fast"`,
  `"bpm": null` and `"key": 7` give `None` and do not fail the track (lenient deserializers). A track on its
  way into a jam has none of the three: what `src/jam/session.rs` sends is byte for byte as before.
- [ ] **Step 3:** Run both, see them fail. Implement. In `settings_view.rs`, `player.rs` and
  `audio/mod.rs` treat `Mix` like `Crossfade` for now, so that every `match` is complete. The setting
  does not offer it yet.
- [ ] **Step 4: The live test** `live_tempo_and_key` in `mod live` of `src/tidal.rs`, ignored like
  `live_playlist_edit`: reads the ids in `OXYTIDE_TRACKS` (comma separated) with `GET {API_URL}/tracks/{id}`
  and prints id, `bpm`, `key`, `keyScale` and nothing else.
- [ ] **Step 5:** Suite. Commit `feat(player): types for transitions, tempo and key of a track`.

The team lead runs the live test once with three songs. If TIDAL gives no tempo or key there, tasks 2
and 3 stay as they are (both are optional), and the user is told that *Blend* will not come up by itself.

---

### Task 2: `beat.rs`, the shape of a song

**Files:**
- Create: `src/beat.rs`, `src/beat/store.rs`
- Modify: `src/envelope.rs` (`Collector`, `Whole`, `Loader`, `Waveforms`, `Arrived`), `src/main.rs`
- Reference for the algorithm: the team lead copies the probe's `grid.rs` next to the brief

**Interfaces:**
- Consumes: `Envelope::level(from, to)`, `onsets::Curve::values()` (100 values a second).
- Produces:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    /// Seconds of a beat.
    pub beat: f64,
    /// A first beat of a bar, the earliest that is not before the song.
    pub first: f64,
    /// Share of the onsets within 30 ms of a beat against chance, in the first and the last 60 s.
    pub head: f32,
    pub tail: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub seconds: f64,
    pub sound_from: f64,
    pub loud_from: f64,
    pub loud_to: f64,
    pub grid: Option<Grid>,
}
pub const HAS_BEAT: f32 = 1.6;
pub const STEADY: f32 = 2.0;
impl Shape {
    pub fn of(envelope: &Envelope, onsets: &Curve, bass: &[u8], hint: Option<f32>) -> Option<Self>;
}
// store.rs: the last 2000 songs, `cache` file "shapes", written at most every 30 s and at the end
pub struct Shapes;
impl Shapes {
    pub fn load() -> Self;
    pub fn get(&self, song: u64) -> Option<Shape>;
    pub fn put(&mut self, song: u64, shape: Shape);
    pub fn save(&mut self);
}
// envelope.rs: `with_onsets` also collects the bass
pub struct Arrived { /* as before */ pub bass: Vec<u8> }
```

**Decided:**
- Bass: the mono sum through a second-order Butterworth low-pass at 150 Hz, metered like the envelope.
- Tempo: with a hint, search ±1.5 % around it, and around its half and double if they lie in 60‥200;
  without, 70‥180 as in the probe, then compare the best with its 2/3, 3/4, 4/3 and 3/2. The
  tempo of the hint stays if one end has a beat at it. Between several the distance from chance in
  deviations decides, because a slower beat always has the larger share.
- One tempo for the song. `head` and `tail` are measured with it, each with a phase of its own; if the
  two phases differ by more than 10 ms, `grid` keeps the one of the better end and the other end gets 0.
  Both shares are measured on the grid that is kept, and the bass is asked for each end.
- Beats that wander: the phase is checked in pieces of 8 to 16 s near each edge.
- Half a beat off: compare the rises of the bass on the grid and half a beat beside it, take the larger;
  within 10 % of each other the first sound decides.
- `loud`: at least 8 beats (4 s without a grid) in a row, each above the song's median level − 4 dB.
  `loud_from` is where the first such run begins, `loud_to` where the last ends.
- `grid.first` counts bars back from `loud_from`. `loud_to` goes back to the start of a bar, unless it
  is less than half a beat after one.
- `sound_from`: the first value above −46 dBFS. It need not lie on a beat.
- `None` for less than 20 s of sound. `grid` is `None` below `HAS_BEAT` at both ends.

- [ ] **Step 1: Tests.** A generator `song(parts, bpm, rate)` in the test module makes clicks, a bass
  on every beat or beside it, noise at a given level and fades. Cases, each with its assertion:
  - 86, 111 and 172 BPM, with hint: beat within 0.02 %, `first` within 5 ms, both ends above `STEADY`.
  - 111 BPM without a hint: the same tempo or its half or double.
  - Loud entry at beat 30 of a song that begins with beat 0: `loud_from` at beat 30, and
    `(loud_from - first) / beat` is a multiple of 4.
  - Fade-out over the last 18 s that begins at beat 478 of 111 BPM: `loud_to` at beat 478 ± 0.1 beat.
  - Bass on the beats, louder hi-hats between them: the grid is on the bass.
  - Noise without a beat, and beats that wander by 60 ms: no grid.
  - Hint 120 for a song of 111: no grid at 120 (either 111 or `None`).
  - Silence, 10 s of sound, one single click, an empty curve: `None` or no grid, no panic.
- [ ] **Step 2:** See them fail, implement, see them pass.
- [ ] **Step 3: The store.** Tests with `cache::test_dir()`: 2001 songs keep the newest 2000; a broken
  file gives an empty store; a shape comes back equal; values that are not finite are dropped on load.
- [ ] **Step 4: Ignored test `measured_songs`** reads the folder in `OXYTIDE_SONGS`: `list.tsv` (number,
  tempo, title) and `<number>.f32` (44.1 kHz stereo). It prints one line for each song and asserts:
  tempo with hint within 0.1 BPM of the one in the list, a beat at the ends the list names and none
  at the others. The team lead runs it on the 28 songs.
- [ ] **Step 5:** One `Shape::of` for a song of 5 minutes takes less than 250 ms in a release build,
  measured and written into the report. It runs in the loader's thread within its share of the time.
- [ ] **Step 6:** Suite. Commit `feat(player): find the beat and the loud part of a song`.

---

### Task 3: `transition.rs`, which transition, and where

**Files:** Modify `src/transition.rs`. Test in the same file.

**Interfaces:**
- Consumes: `beat::{Shape, Grid, HAS_BEAT, STEADY}`, `lyrics::Line`.
- Produces:

```rust
pub struct Side<'a> {
    pub shape: &'a Shape,
    /// (0‥11 from C, whether it is minor)
    pub key: Option<(u8, bool)>,
    /// From when to when somebody sings.
    pub sung: &'a [(f64, f64)],
}
/// `fallback`: the length set for the crossfade.
pub fn mix(old: Side, new: Side, fallback: f32) -> Mix;
pub fn key_of(key: Option<&str>, scale: Option<&str>) -> Option<(u8, bool)>;
pub fn sung(lines: &[Line]) -> Vec<(f64, f64)>;
```

**The choice, in this order:**
1. No grid at the end of the old song (`tail < HAS_BEAT`): **Crossfade**.
2. Both steady (`old.tail` and `new.head` ≥ `STEADY`) and tempo within 8 %, the new song's own, half or
   double: **Blend** if both keys are known and fit, else **Rise**.
3. The new song has a beat at its beginning (`head >= HAS_BEAT`), and its loud part begins 3 to 20 s after
   `sound_from`: **Drop**.
4. Else **Echo**.

Keys fit if equal, relative (A minor and C major) or a fifth apart with the same scale.

**Places.** `end` is `old.loud_to`, or the last bar inside the song if that leaves out more than 30 s.

| Kind | `length` | `leave` | `enter` | `takeover` | `tempo` |
|---|---|---|---|---|---|
| Blend, Rise | 8 bars of the old song, 4 if 8 do not fit | `end - length` | `loud_from - length · speed`; if that is before `sound_from` or more than 20 s after it, the first beat of the grid from `sound_from` on | 0.5, Rise 0.6 | `speed` = new beat / old beat (after half or double), `hold` = `length`, `glide` = 8 bars of the new song |
| Drop | `loud_from - sound_from` | `end - length` | `sound_from` | 1 | `SAME` |
| Echo | 0 | `end` | `sound_from` | 0 | `SAME` |
| Crossfade | `fallback`, at most a third of either song | `loud_to - length`, or `seconds - length` if that leaves out more than 30 s | `sound_from`, at most 20 s | 0.5 | `SAME` |

"Does not fit": `leave` would be in the first half of the old song, or `enter + length` in the second
half of the new one.

**Curves.** All others are `PLAIN`.

| Kind | Old song | New song |
|---|---|---|
| Blend | volume (0,1) (.5,1) (.65,.891) (.8,.588) (.9,.309) (1,0); bass (0,1) (.5−b,1) (.5+b,0) (1,0) | volume (0,0) (.1,.309) (.2,.588) (.35,.891) (.5,1) (1,1); bass (0,0) (.5−b,0) (.5+b,1) (1,1) |
| Rise | volume (0,1) (1,.75); filter (0,0) (1,1) | volume (0,0) (.2,.426) (.4,.771) (.55,.935) (.714,1) (1,1); filter (0,−1) (.95,0) (1,0) |
| Drop | volume (0,1) (1,.55); filter (0,0) (1−s,0) (1,.73); repeat one beat at .3 | volume (0,0) (.25,1.6) (1,1.6); bass flat 0 |
| Echo | repeat one beat at .6 | |
| Crossfade | volume, the cosine at 0, .2, .4, .6, .8, 1 | the sine at the same places |

`b` is half a beat as a share of the overlap, `s` eight beats, at most the whole overlap.

**Singing.** A place is free if no sung line of the old song crosses the end of the overlap, none of the
new song crosses its beginning, and in Blend and Rise the two do not sing at the same time for more than
one beat. If it is not free, `end` moves by one bar at a time: up to four bars later, as long as that is
inside the loud part of the song or its first 4 bars after it, then up to four bars earlier. If none is
free, Blend, Rise and Drop become Echo, and Echo stays at the first place. `sung` gives a line from its
start to its end, but at most `1 + 0.4 · words` seconds; with word times to the end of the last word.

- [ ] **Step 1: Tests with the numbers of two measured songs**

```rust
const LONG_INTRO: Shape = Shape { seconds: 277.0, sound_from: 0.097, loud_from: 16.31, loud_to: 258.44, grid: Some(Grid { beat: 60.0 / 111.01, first: 1.177, head: 1.73, tail: 2.08 }) };
const SHORT_INTRO: Shape = Shape { seconds: 230.2, sound_from: 0.0, loud_from: 8.34, loud_to: 228.80, grid: Some(Grid { beat: 60.0 / 172.0, first: 1.363, head: 2.82, tail: 2.51 }) };
```

  - `LONG_INTRO` into `SHORT_INTRO`: `Drop`, new song loud at 258.44 s of the old one ± 10 ms.
  - `SHORT_INTRO` into `LONG_INTRO`: `Drop`, loud at 228.80 s ± 10 ms.
  - The other rows of the choice, one case each with made-up shapes, among them 172 into 88 BPM (fits as
    half), 8.1 % apart (does not), unknown keys (`Rise`), an intro of 2.9 s and of 20.1 s (`Echo`).
  - Blend of 120 into 126 BPM: beats of both songs lie on each other at the start, the middle and the end
    of the overlap within 1 ms, computed from `leave`, `enter` and `tempo.passed`.
  - For each kind: 30 s and 20 s are never exceeded, over 20 000 shapes from a seeded generator that also
    makes tiny, reversed, infinite and NaN values; every number of the `Mix` is finite, `leave` lies in the
    old song, `enter` in the new one, `length ≥ 0`.
  - Singing: a line over the end moves it by whole bars; four sung bars on both sides give `Echo`; without
    lyrics nothing moves.
  - `key_of`: `("D", "MAJOR")`, `("Eb", "MINOR")`, `("FSharp", "MAJOR")`, `("F#", "MAJOR")`, unknown words.
- [ ] **Step 2:** See them fail, implement, see them pass.
- [ ] **Step 3:** Suite. Commit `feat(player): choose a transition from two songs`.

---

### Task 4: Stretching in the decoder thread

**Files:**
- Create: `src/audio/stretch.rs`
- Modify: `src/audio/decode.rs` (`Feed::start`, `Job::run`), its callers in `src/audio/mod.rs`

**Interfaces:**
- Consumes: `transition::Tempo`.
- Produces: `Feed::start(source, codec, start_at, known_duration, tempo: Tempo, out_rate, ring)` and

```rust
/// Changes the tempo of interleaved stereo and keeps the pitch.
pub struct Stretch;
impl Stretch {
    pub fn new(rate: u32, tempo: Tempo) -> Self;
    /// Hands on what is ready. Once the tempo is the song's own again, samples pass unchanged.
    pub fn push(&mut self, stereo: &[f32], out: &mut Vec<f32>);
    pub fn finish(&mut self, out: &mut Vec<f32>);
}
```

**Decided:** WSOLA as in the probe (`dsp.rs`, copied next to the brief): Hann window of 46 ms, half of it
as the step, search ±12 ms, coarse in steps of 8 samples and then fine; sizes follow the rate. It works on
a stream with a bounded buffer. It sits before the resampler, at the stream's own rate. The place in the
song after `n` frames is `start + tempo.passed(n / rate)`; the search moves the sound by at most 12 ms
around that and never adds up. When the glide is over, the last window fades into the untouched samples at
the exact place. `Tempo::SAME` creates no `Stretch` at all.

- [ ] **Step 1: Tests**
  - `Tempo::SAME`: the ring holds the same bits as before the change, for FLAC and AAC.
  - A 1 kHz tone at 0.93 and 1.08: 1000 ± 2 Hz, level within 0.5 dB, length as `Tempo` says ± one step.
  - Clicks every 0.5 s at speed 1.05, hold 8 s, glide 16 s: each click is heard where the inverse of
    `passed` puts it, ± 12 ms, over 60 s.
  - After the glide the samples equal the source bit for bit, from the place `passed` gives.
  - Pieces of 1, 7, 1152 and 65 536 samples give the same output.
  - The end of the song inside the hold: everything is handed on, `finished` is set, no hang.
  - A stop during a stretch ends the thread within 100 ms.
  - The buffer never holds more than one second.
- [ ] **Step 2:** See them fail, implement, see them pass. Write down the time for 30 s of 44.1 kHz and of
  192 kHz stereo in a release build; more than 5 % of real time is a finding.
- [ ] **Step 3:** Suite. Commit `feat(player): change the tempo of a song without its pitch`.

---

### Task 5: The mixer plays a `Mix`

**Files:**
- Create: `src/audio/voice.rs` (a deck's curves and filters)
- Modify: `src/audio/output.rs`, `src/eq.rs` (`Coeffs` and `Filter` for `voice.rs`, the limiter's switch)

**Interfaces:**
- Consumes: `transition::{Voice, Repeat}`.
- Produces:

```rust
// output.rs
#[derive(Clone, Copy)]
pub struct Overlap { pub at: u64, pub frames: u32, pub takeover: u32, pub old: Voice, pub new: Voice, pub repeat: Option<(u32, f32)> }
enum MixCmd {
    /* as before */
    /// Once the current deck has played `at` frames, the queued one sounds with it.
    Overlap(Overlap),
    /// Room for the repeats: two seconds of stereo. Sent once for each output.
    Room(Box<[f32]>),
}
enum MixEv {
    /* as before */
    /// The queued deck has begun to sound; the current one stays the current one.
    Entered { id: u64 },
}
// eq.rs
impl EqChain { pub fn limit(&mut self, is_on: bool); }   // on top of the equalizer's own
```

**Decided:**
- A field `entering: Option<Slot>` beside `current`, `queued` and `fading`. At `at` the queued deck moves
  there and `Entered` goes out. At `takeover` the two change places: the old one becomes `fading` with the
  rest of its curves, the new one `current`, and `Switched { fade: true }` goes out. `frames` 0 does both
  on one frame. Every deck counts its own `played`.
- If the current deck runs out before the takeover, the takeover happens then.
- `Start` and `Clear` also give back `entering`. `Unqueue` and a new `Overlap` do nothing to a running one.
- Curves are read every 32 frames and values glide between. A voice whose volume is not 0 at the edge of
  the overlap gets a ramp of 5 ms there.
- Bass: `x + (1 − bass) · (high(x) − x)`, `high` a Butterworth high-pass at 200 Hz (21 dB at 60 Hz, 6 dB
  at 150 Hz; subtracting a low-pass at 150 Hz takes only 5 dB off at 60 Hz). Filter: Butterworth, second
  order, at the frequency `Voice` names; it is mixed in with `min(|x| / 0.05, 1)`, so that 0 leaves the
  samples as they are. A deck without an overlap has no filter in its way.
- Repeat: the last `every` frames of the old song before the end of the overlap, after its curves, are
  kept and played three times from there on, at `level`, half and a quarter of it, each with ramps of 5 ms.
  A pause stops them, `Start` and `Clear` end them. `every` is cut to the room there is.
- The limiter is on from `at` until the old song and its repeats are gone.

- [ ] **Step 1: Tests**, with the test mixer that `output.rs` has:
  - Crossfade over `MixCmd::Crossfade` and the gapless change: bit for bit as before.
  - Two constant signals and Blend's curves: the sum over time equals the curves within 1 %.
  - A 60 Hz and a 2 kHz tone: with `bass` 0 the low one falls by at least 20 dB, the high one by less
    than 0.5 dB; `filter` 0 changes no bit; `filter` 1 and −1 take away 60 Hz and 8 kHz by 24 dB.
  - `Entered` at frame `at`, `Switched` at `at + takeover`, exactly; `played` of both decks right at
    every buffer size of 1, 64, 441 and 1024.
  - `frames` 0: the last sample of the old and the first of the new song are neighbours; both ramps.
  - Repeats: at the right frames, at .6, .3 and .15; silent after the third.
  - No step between two samples above 1.5 times the largest of the sources, for all five kinds, sine and
    noise, and with a pause in the middle.
  - Two full-scale songs never leave −1‥1, and the equalizer switched off stays bit for bit outside.
  - The current deck ends early, `Clear` in the middle, `Start` in the middle: every slot comes back as
    `Done` exactly once.
  - The callback does not allocate: run an overlap under the counting allocator that the tests have, or
    add one in the test module.
- [ ] **Step 2:** See them fail, implement, see them pass. Write down the time for one callback of 1024
  frames at 192 kHz with an overlap running, release build. Less than a tenth of the buffer's time.
- [ ] **Step 3:** Suite. Commit `feat(player): mix two songs with curves, filters and an echo`.

---

### Task 6: The engine plans, hands over and seeks

**Files:** Modify `src/audio/mod.rs`; callers of `AudioCmd::Preload` in `src/app.rs` and
`src/app/jam.rs` (they pass `Follow::AsSet`).

**Interfaces:**
- Consumes: `Feed::start` with a `Tempo`, `MixCmd::{Overlap, Room}`, `MixEv::Entered`.
- Produces:

```rust
AudioCmd::Preload { /* as before */ follow: Follow }
/// The same next song with another transition. Does nothing if another song waits.
AudioCmd::Refollow { track_id: u64, follow: Follow }
/// The next song has begun to sound under the current one, which stays the current one.
AudioEv::Entered { track_id: u64 }
AudioEv::Started { /* as before; with a mix, `start` is where the new song is at the takeover, `fade` the overlap in s */ }
```

**Decided:**
- `Deck` keeps its `Tempo`; `position` is `start + tempo.passed(played / rate)`.
- `preload` with a mix begins the deck at `enter` with its tempo. The mode `Mix` with `AsSet` takes the
  path of the crossfade. `Gapless` takes that of `Off`, also for the output's rate.
- `Refollow` makes a new deck, unless the overlap is running or fewer than 3 s are left before the old or
  the new `leave`; then what is there stays.
- `cur` stays the old deck until `Switched`. Until then `Progress`, `Timing`, `BrokeOff` and `Seek` are
  about it. `Entered` is passed on to the app.
- A seek to 1 s before `leave` or later, or during the overlap before the takeover, plays the current song
  from there and makes the next song's deck again at 0 with `Follow::Gapless`. An earlier seek keeps the
  mix, and `Overlap` is sent again for the new deck. After the takeover a seek is one in the new song, and
  the old one is gone.
- A next song that fails before it has entered: as today. One that breaks off during the overlap before the
  takeover: the current song goes on in full, `PreloadFailed`. The current song breaks off during the
  overlap: the new one takes over at once.
- `ClearPreload` during the overlap does nothing. `SetTransition` to another mode takes back a mix that has
  not begun.
- The output lost during the overlap: `OutputFailed`, as today, and nothing plays on.

- [ ] **Step 1: The reference.** Before any change, a test records the output of the listener for *Gapless*
  and *Crossfade* (FLAC, AAC, two rates) as a hash and keeps it as a constant. It stays in the suite.
- [ ] **Step 2: Tests** with the `Player` of `src/audio/mod.rs`:
  - `a_mix_takes_over_at_its_place`: events in the order `Entered`, `Started`; `Progress` before it is about
    the old song only; `start` equals `enter + tempo.passed(takeover · length)` ± 30 ms.
  - Every point of *Decided* above as a test of its own, a seek at five places among them (well before, 1 s
    before, in the overlap, right after the takeover, back to 0).
  - Pause and play in the overlap: both songs stand still and go on, `start` unchanged.
  - `Load` in the overlap: only the new song is heard.
  - Four songs in a row, each with a mix of another kind: `position` of each deck agrees with a count of
    the frames heard, ± 1 ms.
  - Songs of 44.1 and 96 kHz: with a mix one rate, with `Gapless` the output is opened again as today.
- [ ] **Step 3:** See them fail, implement, see them pass. Suite. Commit
  `feat(player): carry a planned transition from one song to the next`.

---

### Task 7: The app: analysis, planning, setting, texts

**Files:**
- Create: `src/app/mixing.rs`
- Modify: `src/app.rs` (`handle_audio_events`, `stream_ready`, `refresh_preload`, fields),
  `src/app/pieces/waveforms.rs`, `src/app/settings_view.rs:221`, `src/app/pieces/player.rs:161`,
  `src/net.rs` (`Ev::Lyrics` of the next song), `src/demo.rs`, `README.md:35`, `API.md:291`

**Interfaces:**
- Consumes: `transition::{mix, sung, key_of, Side, Follow}`, `beat::{Shape, Shapes}`, `AudioCmd::Refollow`,
  `AudioEv::Entered`.
- Produces: `App::follow(&self) -> Follow` for the preloaded song, and in the settings the choice *Mix*.

**Decided:**
- `App::follow`: `AsSet` unless the mode is `Mix`. `Gapless` in a jam, and for two songs of one album whose
  track numbers follow each other. `Mix(..)` if both shapes are there, else `AsSet`.
- Shapes: with the mode `Mix`, and outside a jam, a missing shape of the current or the next song is a
  reason for the loader to load a song, also with the window hidden, the timeline off and *Waveform of the
  whole song* off. All its other rules stay: settled for 2 s, one at a time, not while playback runs short,
  refusals, `LONGEST`. With *Data saver* only for saved songs. A shape that is kept needs no load.
- The next song's lyrics: one `Cmd::LoadTrackInfo` when its shape is there and the mode is `Mix`, not with
  *Data saver*. The answer goes only to the planning unless the song has become the current one. Without
  lyrics nothing is sung.
- In each tick `follow` is worked out only if something it depends on has changed, and sent with `Refollow`
  if the result differs, up to 10 s before the old or the new `leave`.
- From `Entered` until `Started`, `refresh_preload` leaves the preloaded song alone. If the queue changes
  meanwhile, it plays on from the song that has entered.
- `Started` with `start > 0`: position, resume position, Discord, lyrics and `Listen` begin there. The
  cover's change takes the rest of the overlap.
- Setting: *Gapless*, *Crossfade*, *Mix*. Help of *Mix*: "Songs change like in a DJ set: on the beat where
  the tempo allows it. Quiet endings may be cut short, and both songs play at one sample rate." The slider
  stays, with the help "How long two songs overlap where Mix finds no beat." in this mode.
- The note `crossfade` of the status line says `MIX`. `API.md` says so.
- README: "**Gapless, crossfade or Mix**", and one sentence in the words of the setting.
- Demo: `OXYTIDE_DEMO_STREAM` with two addresses separated by a comma plays them in turn, so that a mix can
  be tried without an account.

- [ ] **Step 1: Tests** with `TestApp`:
  - `follow` for each case above, among them a single song on repeat, shuffle inside an album and a queue
    of one song.
  - The loader is asked with the window hidden in *Mix* and not in *Crossfade*; with *Data saver* only for a
    saved song; not again for a song whose shape is kept; not in a jam.
  - `LoadTrackInfo` for the next song once; its lyrics do not appear under the current song.
  - A shape that arrives late sends one `Refollow`; ten ticks without news send nothing; 9 s before `leave`
    nothing is sent.
  - `Entered`, then a changed queue, then `Started`: the right song is current, the queue goes on after it.
  - `Started` with `start: 21.5`: position, `last_position`, Discord and the lyrics' line say 21.5.
  - The page with the settings at three window sizes, in every design (`odd_designs.rs` runs as it is).
  - With *Gapless* and *Crossfade* the commands sent over a whole song are those from before the branch.
- [ ] **Step 2:** See them fail, implement, see them pass.
- [ ] **Step 3: Pictures** of the setting in Flood and Glass through the headless script, looked at. The
  timeline over a mix in the demo: the playhead glides to its new place and never runs backwards.
- [ ] **Step 4:** Suite and `nix flake check -L`. Commit `feat(player): transitions like a DJ's`.

---

### Task 8: 50 songs, test version, measurements (team lead)

- [ ] `measured_songs` on the 28 free songs, and both songs of the user through the finished code: the
  places must be those of task 3.
- [ ] An ignored live test `live_shapes` in `src/beat.rs`: reads the ids in `OXYTIDE_TRACKS`, loads each
  with the smallest stream through the app's own loader, one after the other, keeps no audio, and prints
  tempo, TIDAL's tempo, both shares, the loud part and the transition to the next song. Run once with 50 of
  the user's most played songs, with the user's account. Every tempo that differs from TIDAL's by more than
  1 % other than half or double is looked into.
- [ ] CPU of the app while a song plays, during an overlap and with *Gapless*, against the commit before.
- [ ] A test version for the user with a private copy of the settings, and a list of ten pairs from the 50:
  two for each kind. The user listens. What they dislike is changed before the pull request.
- [ ] Final review of the whole branch by a fresh agent (opus, xhigh), findings fixed in one pass.
- [ ] Signed commits, pull request. Merging only when the user says so.
