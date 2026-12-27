# Word-by-Word Lyrics from LRCLIB Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** With a setting that is off by default, Oxytide asks LRCLIB for a song's word times, checks
them against the sound of the song and shows them on the timeline where they pass. A single song can
be switched back to TIDAL's lines.

**Architecture:** `src/lrclib.rs` reads an answer of LRCLIB into the existing `model::Lyrics` and
later fetches it. `src/onsets.rs` turns the samples that the waveform loader already decodes into an
onset curve and holds the check. `src/words.rs` holds what the app knows about each song and decides
what is shown; `src/app/pieces/words.rs` connects that to the app. The timeline's word mode exists
and is not rebuilt.

**Tech Stack:** Rust, egui/eframe 0.31, reqwest and tokio as they are in the tree, `eq::fft`. No new
crates.

**Spec:** `docs/superpowers/specs/2026-12-27-word-lyrics-design.md`. It is the authority; this plan is
an argument for how to get there. Where they differ, the spec counts and the difference is reported.
Rules for builders: `.superpowers/sdd/2026-12-27-word-lyrics/rules.md` (binding, read first).

## Tasks, models and what the test version shows

One pull request. The user gets a test version after task 5, with the two lists of the spec's section
"Shows and does not show".

| Task | What | Model, effort |
|------|------|---------------|
| 1 | Read an answer of LRCLIB: the reader for `lyricsfile`, the limits, the conversion | opus, high |
| 2 | The onset curve and the check, proved against the Python of the test; the loader computes the curve | sonnet, high |
| 3 | Ask LRCLIB: request, limits, pacing, `Cmd` and `Ev`, an answer from a file for the demo mode | opus, high |
| 4 | The app decides and shows: when to ask, the stores, the setting, the switch for one song | opus, medium |
| 5 | The change from lines to words on the timeline and in the column | sonnet, high |
| 6 | Documentation, pictures, CPU against today, the two lists | sonnet, high |

Tasks 1 and 2 do not need each other. 3 needs 1, 4 needs 1 to 3, 5 needs 4.

**Order of work.** Two worktrees: 1 and then 3 in the first, 2 at the same time in the second; the
commit of 2 is taken over with `git cherry-pick` before 4. The documentation, the scripts and the
runs of the commit before the branch in task 6 need nothing from 4 and 5 and are done while those
are built. The user gets the test version as soon as task 5 is reviewed, not after task 6: they try
it while the rest of task 6 runs.

## Global Constraints

- **No task contacts LRCLIB or TIDAL**, and none uses the user's account, `~/.config/oxytide`, the
  installed Oxytide or the user's test version. Tests talk to servers on 127.0.0.1 that the test
  starts. Live runs use `OXYTIDE_DEMO=1` with folders of their own through
  `DIR=<worktree> ~/.cache/scratch/format/step4/t.sh <command>`.
- **The check is not tuned.** Gate at least 2, window -53 to +57 ms, at most 7 % of gaps under
  100 ms, and every constant of the curve. A test that fails against the frozen numbers below means
  the port is wrong.
- Glass, Board, colour themes and custom themes look as before, pixel for pixel, with the setting
  off and on. With the setting off the app sends nothing new, computes nothing new and looks as
  before in every theme.
- No new crates, no change to `NativeOptions`.
- Everything in git is English. No comments unless they say what the code beside them cannot.
  Conventional commits with the subject this plan names, signed, one per task, never pushed. No
  attribution to any tool in commits or files.
- Commands run through `cd <worktree> && timeout 900 ~/.cache/scratch/nd.sh <command>`. Before each
  commit: `cargo test --workspace --locked`,
  `cargo check --package oxytide --no-default-features --locked`,
  `cargo clippy --workspace --all-targets --locked -- -D warnings`, each with its real exit code.
  After task 6 also `nix flake check -L`.
- TDD: the failing output and the passing output of each test are written into the task's report.
  Mutations run through the shared runner (`rules.md`, last section), never in the working tree: the
  ones a task names and at most five more, all together at the end of the task.
- A task is green by itself. Code that only a later task calls gets
  `#[cfg_attr(not(test), expect(dead_code, reason = "…"))]`, and the task that uses it removes that.
- What comes from the net is hostile: no panic, no hang and bounded memory for any bytes.
- Gliding values depend on time (`ui::glide_time`, `ui::frame_time`), redraws go through
  `ui::repaint_in`. Parts that are skipped take as many automatic egui ids as when they are drawn.
- `src/audio/decode.rs` is being changed on `fix/low-quality-speed` (the rate of the lowest quality,
  padding at the end). This plan uses only `Piece::rate` and `Piece::stereo` as `audio::read_all`
  hands them on. Task 2 fetches and rebases onto `origin/main` first if that branch is merged.

## Review Focus

Five ways this can go wrong, and the tests that stand against each:

1. **Something leaves the machine that should not.** Task 4: no `Cmd::WordLyrics` with the setting
   off, for a song that is switched off, without a curve while TIDAL has lyrics, with a hidden
   window, offline, and never for a song that is not the current one. Task 3: the request holds the
   four parameters and the User-Agent and no header of TIDAL's.
2. **The port judges differently from the tested rule.** Task 2: the frozen numbers.
3. **A hostile answer.** Task 1: every limit of the spec's table has a test at the limit and one
   beyond it; random bytes and every cut of a real answer end without panic and in bounded time.
   Task 3: the body's limit.
4. **Oxytide hammers LRCLIB or works for nothing.** Task 3: the gap between requests,
   `Retry-After`, refusals. Task 4: over an hour of simulated time a song that is not found is asked
   about once, and a failing one four times; the curve is computed only with the setting on; a
   waveform is loaded a second time at most once per song.
5. **A jump or a flash.** Task 5: opacity, zoom and scroll position are continuous over the
   exchange, frame by frame. Task 4: the usual song change shows words without showing lines first.

---

### Task 1: Read an answer of LRCLIB

**Model:** opus, high.

**Files:**
- Create: `src/lrclib.rs`, `src/lrclib/yaml.rs`
- Modify: `src/main.rs` (`mod lrclib;`), `src/tidal.rs:1358` (`parse_synced_lyrics` becomes
  `pub(crate)`, nothing else there changes)

**Interfaces:**

```rust
// src/lrclib.rs
pub struct Record {
    /// Lines, text and, if the record has them, the times of the words, as the views take them.
    pub lyrics: crate::model::Lyrics,
    pub words: Option<Words>,
}
pub struct Words {
    /// The start of every word LRCLIB times, in seconds, for the check.
    pub starts: Vec<f64>,
    /// The share of gaps under 100 ms between neighbouring words of a line.
    pub short_gaps: f32,
}
/// `None`: nothing to show (instrumental, no text, no JSON).
pub fn read(body: &[u8]) -> Option<Record>;

// src/lrclib/yaml.rs
pub(super) enum Node { None, Text(String), Map(Vec<(String, Node)>), List(Vec<Node>) }
pub(super) fn read(text: &str) -> Option<Node>;
```

What `read` must do is the spec's sections "LRCLIB", "What is believed of an answer" and decisions
10 and 11. Points that are easy to miss:

- `lyrics.word_times` has one entry per line of `lyrics.synced`, and one pair per piece that
  `split_whitespace` makes of that line's text, because `lyrics::build` (src/lyrics.rs) only takes
  them then. So the text of a line is the texts of its words joined, with the spaces they carry.
- The times for the check are LRCLIB's own words in milliseconds, before any joining or splitting.
- A record has `words` only if every line with text has words that spell it. Otherwise
  `word_times` is empty and the lines come from `syncedLyrics`.
- The reader takes `key: value`, `- item`, nesting by indentation (a sequence may stand at the
  indentation of its key), comments, and scalars on one line: plain, `'…'` with `''`, `"…"` with
  the escapes `\\ \" \/ \n \t \r \0 \xNN \uNNNN`. A scalar is always text. Unquoted `null`, `~` and
  an empty value are `Node::None`. A block scalar (`|`, `>`) is skipped with its lines and gives
  `Node::None`. Tabs for indentation, `{`, `[`, `&`, `*`, `!`, `%`, `---` after the first line, a
  second document, a key twice in a map, depth over 8 and anything else it does not know give `None`
  for the whole file.

- [ ] **Step 1: Failing tests for the reader.** The spec's example reads into the expected tree.
  `text: No`, `text: 1.0`, `text: 0x1F`, `text: 2026-12-27` and `text: yes` stay text.
  Each quoted form and escape. Each refused form gives `None`. Run them, see them fail.
- [ ] **Step 2: The reader, until they pass.**
- [ ] **Step 3: Failing tests for `read`.** The spec's example gives three words with the ends
  13.01, 13.64 and 14.9 s. A word `'la la '` gives two pieces with the same times; `'Hal'`, `'le'`,
  `'lu'`, `'jah '` give one piece that starts with `'Hal'`. The last word of a line without
  `end_ms` ends at the next line's start, and the last of the song at its own start.
  Short gaps: the starts 0, 50, 200, 260 ms in one line give 2/3, a line with one word adds
  nothing, a record without gaps gives 0. Every row of the spec's table of limits, at the limit and
  one beyond. Words that do not spell their line, a line with text and no words, `version: '2.0'`,
  `offset_ms: 40`: no `words`, and the lines of `syncedLyrics`, sorted. `syncedLyrics` with a
  time that is no number or lies beyond an hour loses that line. Only `plainLyrics`: text without
  lines. `instrumental: true`, `{}`, `[]`, no JSON: `None`.
- [ ] **Step 4: `read`, until they pass.**
- [ ] **Step 5: Tests against hostile bytes.** With the dice of the tests in `src/lyrics.rs`:
  20000 random byte strings up to 4 KiB, 20000 random mutations of the example (a byte changed,
  a part doubled, a part cut), every prefix of the example, a `lyricsfile` of 512 KiB that is one
  line, one of 100000 lines `- - - -`, and 3000 levels of indentation. None panics, each call ends
  within 200 ms in a debug build, and the result never holds more than the limits allow.
- [ ] **Step 6: Mutations in a throwaway worktree.** Take out the limit on words, the test for
  spelling, and the refusal of `[`; each must turn a named test red. Write the outputs down.
- [ ] **Step 7: The three checks, then commit:** `feat(lyrics): read LRCLIB answers and their word times`

---

### Task 2: The onset curve and the check

**Model:** sonnet, high.

**Files:**
- Create: `src/onsets.rs`
- Modify: `src/main.rs` (`mod onsets;`), `src/envelope.rs` (`whole_song`, `Loader::load`, `Loaded`,
  `Waveforms::load`, `Waveforms::take`), `src/app/pieces/waveforms.rs` (the call sites, which pass
  `false` and drop the curve until task 4)
- Read: `scripts/word-lyrics-check.py`, the spec's section "The check"

**Interfaces:**

```rust
// src/onsets.rs
pub const GATE: f32 = 2.0;
pub const SHORT_GAPS: f32 = 0.07;
pub struct Collector { /* the rate, a ring of samples, the band of the last two frames, the flux */ }
impl Collector {
    pub fn new() -> Self;
    /// Stereo samples as `audio::read_all` hands them on.
    pub fn push(&mut self, rate: u32, stereo: &[f32]);
    /// `None` if the rate changed on the way, lay outside 8000 to 192000 Hz, or nothing came.
    pub fn finish(self) -> Option<Curve>;
}
/// The onset strength of a song, one value per 10 ms.
pub struct Curve(Vec<f32>);
impl Curve {
    /// How far the best shift near 0 stands above the others; `starts` in seconds.
    pub fn gate(&self, starts: &[f64]) -> f32;
}
pub fn accepts(curve: &Curve, starts: &[f64], short_gaps: f32) -> bool; // gate >= GATE, finite, short_gaps <= SHORT_GAPS

// src/envelope.rs
pub struct Arrived { pub song: u64, pub envelope: Envelope, pub onsets: Option<crate::onsets::Curve> }
impl Loader { pub fn load(&mut self, song: u64, source: Source, codec: Option<String>, seconds: f64, with_onsets: bool); }
pub enum Loaded { Done { song: u64, envelope: Envelope, onsets: Option<crate::onsets::Curve> }, Failed { .. } }
impl Waveforms {
    pub fn load(&mut self, song: u64, info: StreamInfo, seconds: f64, with_onsets: bool);
    pub fn take(&mut self, is_offline: bool) -> Option<Arrived>;
}
```

The maths is `fixed`, `norm`, `curve` and `gate` of the script, value for value:

- Frame size: 2 to the power of `round(log2(1024 · rate / 22050))`. Frame `i` covers the samples
  from `floor(i · rate / 100) - size / 2` on, zeros outside the song, and there are
  `floor((n + size / 2) · 100 / rate)` frames for `n` samples. Window: `0.5 - 0.5 · cos(2π k / (size - 1))`.
- Band: the bins whose frequency `k · rate / size` lies from 200 to 4000 Hz, both included.
- `level` is the mean magnitude of the band, `run = level / 300 + run · 299 / 300` starting from 0,
  each magnitude becomes `ln(1 + 5 · magnitude / (run + 1e-6))`.
- Flux of frame `i`: the sum over the band of `max(s[i + 1] - s[i - 1], 0)`; first and last frame 0.
- `norm`: weights `0.5 - 0.5 · cos(2π k / 300)` for `k` in 0 to 300, divided by their sum;
  `mean[i]` is the weighted sum over `flux[i - 150 ..= i + 150]` with zeros outside, `dev[i]` the
  root of the same over `(flux - mean)²`, at least 0.001; the value is
  `(flux - mean) / (dev + 0.3 · median(dev))` clipped to -1 … 4. The median of an even count is the
  mean of the two in the middle.
- `gate`: for the shifts `(k - 150) · 10 ms`, `k` in 0 to 300, the mean over all starts of the curve
  at `start + shift`, linear between two values and 0 before the first and after the last value.
  Smooth with (0.25, 0.5, 0.25) and zeros beyond the ends. The result is
  `(max over k in 145..=155 - median of all 301) / deviation of all 301`, the deviation with a
  divisor of 301. No starts or a deviation of 0 give a value that `accepts` refuses.
- The collector works in one pass and keeps no spectrum but the band of the last two frames. A
  song of 20 minutes costs at most 1 MB while it loads.
- In `whole_song` the collector's work lies between `began` and `began.elapsed()`, so it is paid
  from the loader's share of a core like the rest. A song that the envelope's collector gives up
  gets no curve.

**The frozen numbers.** Printed by
`~/.cache/scratch/format/lrc-tools/third/py.sh scripts/word-lyrics-check.py` on 2026-12-27, before
any Rust:

```
rate 22050 size 1024: samples 1543500 first [-0.20886649191379547, -0.0945151224732399, 0.1263802945613861] sum of squares 10141.072531
  curve: 7002 values; at 500, 1234, 3000, 5000, 6999: [1.6702, -0.2654, 1.2533, 1.019, 0.1389] mean 0.00074
  words moved by    0 ms: gate 8.5654 at  -10 ms, short gaps 0.0000, accepted True
  words moved by  300 ms: gate 0.3479 at  -10 ms, short gaps 0.0000, accepted False
  words moved by  -30 ms: gate 8.5503 at   20 ms, short gaps 0.0000, accepted True
  words moved by   80 ms: gate -0.2905 at  -50 ms, short gaps 0.0000, accepted False
  words moved by  -80 ms: gate 5.0687 at   50 ms, short gaps 0.0000, accepted True
rate 44100 size 2048: samples 3087000 first [-0.20886649191379547, -0.09455487877130508, 0.12648671865463257] sum of squares 20330.923448
  curve: 7002 values; at 500, 1234, 3000, 5000, 6999: [1.5486, -0.1188, 1.5318, 0.9509, -0.0268] mean 0.00092
  words moved by    0 ms: gate 8.5557 at  -10 ms, short gaps 0.0000, accepted True
  words moved by  300 ms: gate 0.3024 at  -20 ms, short gaps 0.0000, accepted False
  words moved by  -30 ms: gate 8.5384 at   20 ms, short gaps 0.0000, accepted True
  words moved by   80 ms: gate -0.2959 at  -50 ms, short gaps 0.0000, accepted False
  words moved by  -80 ms: gate 5.0281 at   50 ms, short gaps 0.0000, accepted True
first line of the lyric, ms: [5015, 5391, 5951, 6516, 6839, 7129] last word: 60479 words: 84
```

Words moved by -80 ms pass because the best shift inside the window (+50 ms) still reaches the
flank of the peak. That is the rule as tested, not a fault of the port.

- [ ] **Step 1: The made-up song in Rust** (test code): `Dice`, `lyric`, `song` and `heard` of the
  script, with the same order of additions. Test: the count of samples, the first three samples
  within 1e-7, the sum of squares within 0.01, the first line and the last word, for both rates.
  This test passes before any curve exists; it proves both sides hear the same song.
- [ ] **Step 2: Failing tests against the frozen numbers.** For both rates: 7002 values, the five
  values of the curve within 0.01, the mean within 0.001, each of the five gates within 0.02, each
  `accepts` as printed. If a value misses, the port is wrong; sums may be kept in `f64`, the
  tolerances stay.
- [ ] **Step 3: `Collector`, `Curve` and `accepts`, until they pass.**
- [ ] **Step 4: More tests.** The song pushed in pieces of 1, 577 and 4096 frames gives the same
  curve as in one piece, value for value. Silence, one sample, and a song shorter than a frame give
  a curve that `accepts` refuses, without NaN. A rate that changes gives `None`; so do 4000 Hz and
  400000 Hz. `accepts` refuses a short-gap share of 0.0701 and takes 0.07; it refuses a gate of NaN.
- [ ] **Step 5: The loader.** Failing tests in `src/envelope.rs` beside the loader's own: with
  `with_onsets` a loaded file gives `Loaded::Done` with a curve of the file's length in 10 ms
  steps; without it `onsets` is `None` and the collector is never built; a failed or given-up load
  carries none. Then the change, until they pass. The loader's existing tests stay as they are.
- [ ] **Step 6: Mutations in a throwaway worktree.** Move the window of the gate to `140..=150`,
  drop the running mean, read the curve without interpolation: each turns a frozen number red.
- [ ] **Step 7: The three checks, then commit:** `feat(lyrics): check word times against the sound of the song`

---

### Task 3: Ask LRCLIB

**Model:** opus, high.

**Files:**
- Modify: `src/lrclib.rs`, `src/net.rs` (`Cmd`, `Ev`, the worker), `src/demo.rs` (the demo worker),
  `src/app.rs` (the new event is taken and dropped until task 4)
- Read: `src/http.rs`, the test server in `src/tidal.rs` (`serve`), the spec's sections "LRCLIB"
  and "When it does not answer"

**Interfaces:**

```rust
// src/lrclib.rs
#[derive(Clone, Debug, PartialEq)]
pub struct Ask { pub title: String, pub artist: String, pub album: Option<String>, pub seconds: u32 }
pub enum Answer {
    Found(Box<Record>),
    Missing,
    /// Nobody is to be asked for this long.
    Wait(std::time::Duration),
    /// This song can be tried again later.
    Failed,
}
pub struct Client { /* the HTTP client, the address, when the last request started, how long to stay quiet */ }
impl Client {
    pub fn new() -> Self;                       // https://lrclib.net
    #[cfg(test)] pub fn at(base: &str) -> Self;
    pub async fn get(&mut self, ask: &Ask) -> Answer;
}

// src/net.rs
Cmd::WordLyrics { track_id: u64, ask: crate::lrclib::Ask }
Ev::WordLyrics { track_id: u64, answer: crate::lrclib::Answer }
```

- The client comes from `crate::http::client` with a time-out of 15 s and shares nothing with
  TIDAL's client: no token, no cookie, no header of TIDAL's. Each request sets
  `User-Agent: Oxytide v<CARGO_PKG_VERSION> (https://github.com/wildesPepega/oxytide)`.
- `get` sends `track_name`, `artist_name`, `album_name`, `duration`. On 404 with an album it sends
  once more without `album_name`. Two requests never start less than 500 ms apart, whoever asked.
- The body is read with `crate::http::body` and a limit of 1 MiB, then `lrclib::read`.
  `read` giving `None` for a 200 is `Missing`.
- The table "When it does not answer" maps to `Answer`: 429 and 503 give `Wait` of `Retry-After`
  plus one second (60 s without a usable header, an hour at most). Another 4xx except 404 and 400
  gives `Wait` of 15 minutes the first time and of a year from the second on. While a wait runs,
  `get` answers `Wait` with the rest and sends nothing.
- In the worker one task owns the `Client`. Requests run one after another. While one runs, only
  the newest waiting command is kept; an older one is dropped without an event. `Cmd::WordLyrics`
  needs no session of TIDAL's and joins neither list of read-only commands.
- Debug builds in demo mode: with `OXYTIDE_DEMO_LRCLIB=<file>` the demo worker answers
  `Cmd::WordLyrics` with `lrclib::read` of that file (`Found` or `Missing`), without it with
  `Missing`. Nothing is sent anywhere.

- [ ] **Step 1: A test server that can answer with a status, headers and a body, and that keeps
  each request's line, headers and arrival time.** `serve` in `src/tidal.rs` has no headers; build
  the server for these tests beside them.
- [ ] **Step 2: Failing tests for `get`.** The query holds exactly the four parameters, encoded
  (`&`, `+`, `#`, a space and `ö` in a title). The headers are `user-agent` as above, `accept` and
  what reqwest adds by itself; no `authorization`, no `cookie`, no `x-tidal-…`. 404 then 200: two
  requests, the second without `album_name`, at least 500 ms after the first. 404 twice: `Missing`
  after two requests. No album: one request. 400: `Missing`. 429 with `Retry-After: 7`: `Wait` of
  8 s, and a second `get` within that time sends nothing. `Retry-After` missing, `-1`, `1e9`, a
  date: 60 s, 60 s, an hour, 60 s. 403: `Wait` of 15 minutes, a second 403 after that: a year.
  500, a closed connection, a body of 2 MiB, a body that never ends: `Failed`, each within 20 s.
  A 200 with the spec's example: `Found` with three words.
- [ ] **Step 3: `Ask`, `Answer`, `Client`, until they pass.**
- [ ] **Step 4: Failing tests for the worker**, then the worker: a command gives one event with
  the same `track_id`; three commands sent while the first runs give two events, for the first and
  the third; no command of TIDAL's waits for LRCLIB (a slow test server for LRCLIB does not delay
  a `Cmd` answered by TIDAL's test server).
- [ ] **Step 5: The demo worker**, with a test that reads the spec's example from a file.
- [ ] **Step 6: Mutations in a throwaway worktree.** Take out the 500 ms, the limit of the body,
  and the wait after 429: each turns a named test red.
- [ ] **Step 7: The three checks, then commit:** `feat(lyrics): ask LRCLIB for a song`

---

### Task 4: The app decides and shows

**Model:** opus, medium.

**Files:**
- Create: `src/words.rs`, `src/app/pieces/words.rs`
- Modify: `src/main.rs`, `src/config.rs` (`word_lyrics`, `word_lyrics_off`), `src/app.rs` (state,
  `Ev::Lyrics`, `Ev::WordLyrics`, `tick`, `shortcuts`, `TrackAction`, `TrackCtx`, `track_menu`,
  `apply_track_action`), `src/app/pieces/detail.rs` (`load_track_info`),
  `src/app/pieces/waveforms.rs` (`take_waveform`, `next_waveform`, `waveform_songs`),
  `src/app/pieces/mod.rs:670` and `src/app/pieces/more.rs:420` (the callers of `track_menu`),
  `src/app/settings_view.rs` (the Lyrics section, the shortcuts page)

**Interfaces:**

```rust
// src/words.rs: no egui, a clock that tests can set, like `envelope::Waveforms`
pub enum Tidal { NotYet, Nothing, Text, Lines }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shown { Wait, Tidal, Lrclib, Words }
pub struct Book { /* answers (64), not found (6 h), tries, the wait, what was asked, verdicts, curves (8) */ }
impl Book {
    pub fn follow(&mut self, song: Option<u64>);          // the current song; forgets what was asked for another
    pub fn put_curve(&mut self, song: u64, curve: crate::onsets::Curve);
    pub fn answered(&mut self, song: u64, answer: crate::lrclib::Answer);
    pub fn wants_onsets(&self, song: u64) -> bool;        // the outcome for this song is still open
    pub fn may_ask(&self, song: u64, tidal: Tidal) -> bool;
    pub fn note_asked(&mut self, song: u64);
    pub fn choose(&self, song: u64, tidal: Tidal) -> Shown;
    pub fn lyrics(&self, song: u64, shown: Shown) -> Option<crate::model::Lyrics>; // LRCLIB's, with word times only for `Words`
    pub fn clear(&mut self);
}

// src/app.rs
tidal_lyrics: Option<Lyrics>,   // what TIDAL answered; `lyrics` is what is shown
shown: Option<(u64, words::Shown)>,
TrackAction::WordLyrics { track_id: u64, is_on: bool }
```

`self.lyrics` stays the one thing every view reads. It changes in one function of
`src/app/pieces/words.rs`, called once per `tick` after `handle_net_events`, which also bumps
`lyrics_rev`. Task 5 puts the fade in front of that function.

**The rules** (spec, decisions 1 to 8 and "When it does not answer"):

- *Active* for a song: `cfg.word_lyrics`, the song is not in `cfg.word_lyrics_off`, a user is signed
  in, and the app is not `demo::is_silent()`. Not active: `choose` gives `Tidal`, nothing is asked,
  no curve is wanted.
- *Verdict:* as soon as a song has a curve and an answer, `onsets::accepts` runs once with the
  record's `words`. The verdict is kept for the run (at most 512 songs), the curve is dropped. An
  answer without `words` and `Missing` drop the curve too.
- *`may_ask`:* the song is the current one and active, `load_track_info` was called for it in the last
  drawn frame (`info_for` alone is not enough, it keeps the song after the view is closed), the window is seen
  (`!window_hidden`, `sight != Sight::Hidden`), not offline, title and artist are not empty, the
  length lies in 1 to 3600 s, there is no answer, no "not found" younger than 6 hours, fewer than
  four failures with the last at least 60 s ago, no wait, nothing asked in the last 90 s, and
  either the song's curve is there, or `tidal` is `Nothing` and the song has been current for 2 s.
  The app checks what it knows (window, offline, track) and passes the rest to the `Book`.
- *The request:* `title` is `track.title`, `artist` the name of `track.artist` or else of the
  first of `track.artists`, `album` the album's title, `seconds` `track.duration`.
- *`choose`:* `Words` if the verdict is yes. Else `Lrclib` if `tidal` is `Nothing` and there is a
  record. Else `Wait` if `tidal` is `NotYet`, or if LRCLIB was asked about this song, has not
  answered, and the song became current less than 1.5 s ago. Else `Tidal`.
  A wait from LRCLIB (`Answer::Wait`) ends every `Wait` of this kind at once.
- *`wants_onsets`:* active, and the song has no verdict, no answer without words and no fresh "not
  found". `waveform_songs` passes it as `with_onsets` for the current and the next song, never for
  saved songs in the row. `next_waveform` skips a song that has its whole waveform only if it does
  not want a curve or was already loaded a second time in this run.
- A failed request of TIDAL's looks like "no lyrics" (src/net.rs, older than this branch). LRCLIB
  is then asked after 2 s like for a song without lyrics. Accepted; do not change TIDAL's side.
- *The setting* (spec, "The setting and its words", words exactly as there): a `switch_row` as the
  first row of the Lyrics section, off by default, the note below it while `whole_waveform` is off.
  Switching it off calls `Book::clear`.
- *The switch for one song:* `TrackCtx` gets what `track_menu` needs to offer "Hide LRCLIB lyrics
  for this song" for the current song while `shown` is `Lrclib` or `Words`, and "Use LRCLIB lyrics
  for this song" for a song in `word_lyrics_off`. The key W does the same for the current song, with
  the spec's two toasts, and does nothing where the menu would offer neither. It follows the key M
  in `shortcuts` and gets a row on the shortcuts page. `word_lyrics_off` holds at most 5000 ids, the
  oldest dropped first, and is saved through `touch()`.

- [ ] **Step 1: Failing tests for `Book`** with a clock of its own. `choose` for every pair of
  `Tidal` and state of LRCLIB (not asked, asked 1 s ago, asked 2 s ago, missing, record without
  words, words refused, words accepted, waiting). `may_ask` false for each single condition that
  fails. Over one hour, stepping 100 ms and asking whenever `may_ask` allows: a missing song is
  asked once, a failing one four times with at least 60 s between, a song after `Wait(600 s)` not
  before 600 s. The curve is gone after the verdict. 65 answers keep 64, the least used gone.
- [ ] **Step 2: `Book`, until they pass.**
- [ ] **Step 3: Failing tests for the app** with `TestApp` and the helpers of
  `src/app/pieces/timeline.rs` and `waveforms.rs` (`listen`, `answer`, `served`): with the setting
  off no `Cmd::WordLyrics` and no curve over a whole song, and the frames of Flood's detail view
  are the same pixels as on the commit before. With it on: no command before the waveform is
  loaded; one command after; `Found` with accepted words makes `self.lyrics` LRCLIB's with word
  times and `lyrics_rev` rises once; refused words leave TIDAL's. A song change where curve and
  answer are there within 1.5 s never shows TIDAL's lines. The detail view closed before the curve
  arrives, and before the 2 s of a song without lyrics are over: no command until it is open again.
  A hidden window, offline, a song in
  `word_lyrics_off`, Glass with the setting on (no waveform, TIDAL has lyrics): no command. Glass
  and a song without lyrics at TIDAL: one command after 2 s, LRCLIB's lines shown. The next song is
  never asked about. Switching the setting on for a song whose waveform is there loads it once
  more, and only once. Glass with the setting on draws the same pixels as with it off.
- [ ] **Step 4: The state, the tick, the waveform rules, until they pass.**
- [ ] **Step 5: Failing tests for the setting and the switch**, then both: the switch is off in
  fresh settings and in settings files without the field; the menu entry appears and disappears
  as above in a theme with the song's menu in place and in one where it lives in the "…" menu; W
  toggles, shows the toast and survives saving and loading the settings; W while typing in the
  search does nothing; the 5001st id drops the first.
- [ ] **Step 6: Mutations in a throwaway worktree.** Let `may_ask` ignore the setting, the hidden
  window and the curve; let `choose` ignore the verdict: each turns a named test red.
- [ ] **Step 7: The three checks, then commit:** `feat(lyrics): show LRCLIB's words where they pass the check`

---

### Task 5: From lines to words

**Model:** sonnet, high.

**Files:**
- Modify: `src/app/pieces/words.rs`, `src/app/pieces/stage.rs`, `src/app/pieces/timeline.rs`
  (`step_timeline`, `draw_lyrics`), `src/lyrics.rs` (`View::set`)
- Read: spec, decision 7; `src/timeline.rs` (`zooms`, `View::step`), `src/app/pieces/ribbon.rs`

What exists and is kept: while `self.lyrics` is `None`, `Stage::note_lyrics` keeps the zoom of the
song before for up to 4 s, and a changed zoom of the lyrics glides in `timeline::View::step`.
`Shown::Wait` of task 4 therefore already keeps the zoom at a song change.

What this task adds:

- When the shown lyrics of the *same* song are to be exchanged while the timeline draws lyrics
  (their opacity in `draw_lyrics` is above 0), the text first fades out over 0.18 s, then the
  exchange of task 4 happens, then it fades in over 0.25 s. The fade multiplies the opacity that
  `draw_lyrics` already has. It runs on Motion *Calm* too, since nothing moves.
- Without lyrics on the timeline (another level, another design, the view closed) the exchange
  happens at once.
- A song change during the fade ends it; the new song starts with full opacity.
- `lyrics::View::set` keeps `scroll`, `follow_after` and `started` when the track is the same as
  before, so the column glides from where it is to the sung line. For a new track it behaves as
  today.
- The fade is driven by time and asks for frames through `ui::repaint_in` only while it runs.

- [ ] **Step 1: Failing tests.** Frame by frame over an exchange on the Lyrics level with a clock
  of 1/60 s: the opacity never changes by more than 0.12 between two frames, reaches 0 before
  `lyrics_rev` changes and 1 again within 0.5 s; the zoom never changes by more than
  `View::step` allows; the scroll position of the column changes by less than one row per frame.
  On the Song level and in Glass `lyrics_rev` changes in the same tick. A song change in the middle
  of a fade draws the new song's first frame at full opacity. No frame is asked for once the fade
  is over (the count of `repaint_in` calls stays as before the exchange). With the setting off the
  frames of a whole song are the same pixels as on the commit before.
- [ ] **Step 2: The fade and `View::set`, until they pass.**
- [ ] **Step 3: Mutations in a throwaway worktree.** Exchange without fading out; reset the scroll
  in `View::set`: each turns a named test red.
- [ ] **Step 4: The three checks, then commit:** `feat(timeline): fade from lines to words`

---

### Task 6: Documentation, pictures, CPU, the two lists

**Model:** sonnet, high.

**Files:**
- Modify: `README.md` (the paragraph on Flood's full-screen player; a sentence on the setting and
  on what goes to lrclib.net), `API.md:557` (the detail view no longer "does not show lyrics word by
  word") and the section on the Lyrics level, `docs/superpowers/specs/2026-12-27-word-lyrics-design.md`
  (only where the build differs, with the reason)
- Create: nothing in git but the pictures the README needs, if any

Everything runs in demo mode with folders of its own, a headless sway and a sound server of its
own, as in `.superpowers/sdd/2026-12-25-design-detail/task-18-measure-report.md` ("How it was
measured"; the scripts in `~/.cache/scratch/t18` may be copied). The song and the answers come from
`scripts/word-lyrics-check.py --emit <folder>`: `fits.json` passes the check (gate 8.56),
`early.json` is 300 ms early and fails (gate 0.82). They are served through
`OXYTIDE_DEMO_STREAM`, `OXYTIDE_DEMO_WAVEFORM_STREAM`, `OXYTIDE_DEMO_LYRICS=lines` and
`OXYTIDE_DEMO_LRCLIB`. No run contacts LRCLIB or TIDAL; the counting server proves it for the
streams, and a run under `strace -f -e trace=connect` shows no address but 127.0.0.1.

- [ ] **Step 1: The chain, live.** With `fits.json`: after a jump to the song, lines, then the
  fade, then words that stand on the bursts of the made-up song. With `early.json`: lines stay.
  With the setting off: lines, and no curve in the log. The switch for the song by menu and by W.
  Pictures of each, looked at, in the report.
- [ ] **Step 2: CPU against the commit before the branch** (`origin/main`), same build settings, each
  run twice, 45 minutes in all. The instructions are counted while others build; only the loader's
  times and the wake-ups need a quiet machine and come last, in one block of at most 15 minutes:
  - the loader's processor time and the time until a song of 275 s is ready, with the setting off
    (must equal today within the spread of two runs) and on. Marks: ready within 15 s at 700 KB/s,
    and the loader at or below a quarter of a core while it works;
  - instructions per frame of the interface's thread on the Lyrics level: lines with the setting
    off against today (equal within 1 %), and words from LRCLIB against the demo mode's words today
    (equal within 3 %);
  - a minute with the detail view closed and the setting on against today: no more wake-ups.
  A mark that is missed is reported with its numbers and not explained away.
- [ ] **Step 3: The documentation.** README and `API.md` in the user's words; the privacy sentence
  names title, artist, album and length and lrclib.net. Plain prose, as in the rest of both files.
- [ ] **Step 4: The two lists.** Go through the spec's "Shows and does not show" against the build,
  item by item, and correct the spec where the build does something else. Add what the user should
  try with their own songs: a song they know well on the Lyrics level, a jump to another song, a
  song switched off and back, a saved song, the setting off again.
- [ ] **Step 5: `nix flake check -L` and the three checks, then commit:** `docs: word-by-word lyrics from LRCLIB`
