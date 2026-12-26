# Detail View (Relief and Timeline) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Flood gets its own detail view: the cover as a relief of blocks that move with the music, and
below it one time axis with the waveforms of the queue, the song and the lyrics, which also does the
queue panel's job.

**Architecture:** Three new elements (`relief`, `timeline`, `levels`) join the theme format and Flood's
`[detail]` uses them. The maths lives in modules without egui's `Ui` (`src/envelope.rs`,
`src/timeline.rs`, `src/relief.rs`, additions to `src/lyrics.rs`), the OpenGL part in
`src/relief_gl.rs` beside `src/flood_gl.rs`, and the glue in `src/app/pieces/`. Loudness values come
from the decoder of the playing song for free; a background loader for whole songs is the last part.

**Tech Stack:** Rust, egui/eframe 0.31 with glow (OpenGL 3.3 / ES 3.0), symphonia 0.5, the existing
fetch runtime. No new crates.

**Spec:** `docs/superpowers/specs/2026-12-23-design-themes-design.md`, sections "Detail view: Relief and
Timeline", "Lyrics on the timeline", "The waveform of a whole song", "Motion and CPU", "How to build
it", "Numbers from the mockup" and "Probe results". The approved mockup (not in git) decides where the
spec is silent: `.superpowers/brainstorm/618515-1798047332/content/zusammen-v6.html` with `engine.js`,
variant B for word times and variant D for line times. The probe (`~/.cache/scratch/oxytide-probe`,
branch `probe/flood`, read only) is the source for the relief shaders, not for structure.

## Three pull requests

Each part is merged by itself, with a merge commit, on the user's word. Before each pull request the
user gets a test version with their own songs. The last task of each part says what that version shows
and what it does not, and the controller passes both lists on with the build.

| Part | Tasks | A test version shows | It does not show |
|------|-------|----------------------|------------------|
| A: relief and timeline | 1–11 | In Flood: the new detail view with the opening from the front, the relief, the timeline on all three zoom levels, line lyrics on the axis, seeking by click and drag (also into another song), lyrics and credits in the drawer. The waveform of a song grows while it plays. | Waveforms ahead of the playhead or of other songs (thin lines and plain blocks). Queue functions on the queue level: covers do nothing yet and the queue button still opens the drawer. Word-by-word lyrics: no song has word times, only the demo mode shows them. Glass, Board and colour themes look as before. |
| B: queue level | 12–14 | In Flood the queue button opens the detail view on the queue level. Covers play, pause and remove songs, "Clear" empties the queue, dragging the covers reaches up to 150 songs. | Waveforms of songs that have not played (still plain blocks). A queue panel in Flood: it is gone there. In a jam the drawer still has queue and people. |
| C: whole-song waveforms | 15–18 | The waveform of the current and the next song is there a few seconds after the song starts. Saved songs in view on the queue level get theirs from disk. *Settings → Appearance → Waveform of the whole song* switches it off. | Waveforms for the rest of the queue before those songs play. |

B and C both need A and do not need each other. They can swap places.

## Global Constraints

- Glass stays the default theme until step 6. Glass, Board, colour themes and custom themes without
  these elements keep today's full-screen player and queue panel, pixel for pixel.
- No new crates. No change to `NativeOptions`.
- Everything in git is English. No comments unless they say what the code beside them cannot.
  Conventional commits, signed, one per task, never pushed by an implementer.
- Commands run in the devshell: `nix --extra-experimental-features 'nix-command flakes' develop <repo> -c <command>`,
  on this machine through `~/.cache/scratch/nd.sh <command>` with a `CARGO_TARGET_DIR` of the
  worktree's own and a timeout. Per task: `cargo test --workspace --locked`,
  `cargo check --package oxytide --no-default-features --locked`,
  `cargo clippy --workspace --all-targets --locked -- -D warnings`. At the end of each part
  `nix flake check -L`; GitHub runs no check for most changes.
- A task is green by itself. Code that only a later task calls gets
  `#[cfg_attr(not(test), expect(dead_code, reason = "…"))]`, and the task that uses it removes that.
- Implementers never use the user's account, `~/.config/oxytide` or a running Oxytide, and never
  contact TIDAL. Live runs use `OXYTIDE_DEMO=1` with XDG folders of their own, in a headless sway that
  the script stops by its process id. CPU is never measured on a hidden workspace: a hidden window
  draws twice a second.
- All gliding values depend on time: `ui::glide_time` (src/ui.rs:608) for what glides to a goal,
  `ui::frame_time` (src/ui.rs:601) for what runs. Redraws go through `ui::repaint_in` (src/ui.rs:578),
  never `request_repaint()`.
- Nothing is animated and nothing is loaded while `Sight::Hidden` (src/app/sight.rs).
- Relief and timeline register no automatic egui ids. Every interactive area has an id with its
  content in it (song id and place in the queue), made with `allocate_for` (src/app.rs:6193) or
  `ui.interact`. Parts out of view register nothing.
- OpenGL objects belong to one window. `App::detach` (src/app.rs:2774) drops them, including the state
  "failed", as it does for `cover3d` and `flooded`.
- Relief, timeline and the opening are painted on the background layer, below menus, dialogs, toasts
  and the drawer.
- Loudness values are kept in memory only, never on disk.
- Sizes that depend on the window are clamped with `min` and `max` in an order that cannot panic
  (`f32::clamp` panics when rounding puts the lower bound above the upper one).
- A frame that shows a large text in a new size costs 4 to 19 ms once. Text sizes on the timeline
  change only when the song, its lyrics or the window height change, in steps of 4 points.
- The texture cache holds 96 MiB (src/app.rs:5172). The detail view asks for the 750-pixel cover of the
  current song and 320-pixel covers of at most twelve other songs.

## Decisions the spec left open

Each has its price if it turns out wrong. Those marked ★ are the ones the user will notice.

1. ★ **One held picture per movement of the opening.** The spec proposed drawing both views in every
   frame of the opening. Two views in one frame would register every piece that both have
   (`controls`, `title`, `artist`) twice under the same id, and `PieceRects` describes one view. So:
   when the view opens, the main view is drawn one last frame and copied, then the detail view is
   drawn live and the copy covers what the opening has not reached. When it closes, the detail view is
   copied and the main view is live, so the closing edge meets the moving front. Price: for under a
   second the copied view stands still, and while closing the playhead does not glide back to the
   front. A reversal in mid-movement keeps the roles and runs backwards.
2. **The live waveform comes from the decoder.** The decode thread already holds every sample of the
   playing song (src/audio/decode.rs:355–368). It measures loudness there and the engine sends it on.
   This is always on, in every theme, and costs one addition per sample. Price: none found; the
   interface gets one event per second of decoded audio.
3. ★ **Whole songs: only the current and the next one, as the spec says**, plus saved songs in view on
   the queue level, which cost no traffic. The other songs of the queue are plain blocks until they
   play. Price: the queue level looks emptier than the mockup. `envelope::AHEAD` is the one number to
   raise; each further song costs about 2.7 MB and one stream request to TIDAL.
4. **The loader asks for `LOW` and nothing else.** `stream_info_from` (src/tidal.rs:1241–1258) goes on
   to better qualities when a lower one fails, which would pull a lossless file for a picture. The
   loader's request fails instead and the waveform grows while playing. It never uses the `Prepared`
   cache (src/net.rs:599–614), whose entries are for playing. Price: a song without a `LOW` stream has
   no waveform ahead.
5. **The loader takes a quarter of one core.** It sleeps three times as long as each piece of decoding
   took. A song of four minutes is ready after a few seconds. Songs longer than 20 minutes are not
   loaded (a one-hour mix is 43 MB at 96 kbit/s). A failure is not tried again for that song in this
   run. If TIDAL refuses a request (429 or 403), no waveform is asked for during the next 15 minutes,
   and after a second refusal none for the rest of the run. Price: mixes only ever show what was
   heard, and one song that TIDAL refuses for its own reasons costs the others 15 minutes.
6. **Loudness is the RMS of 10 ms, stored as one byte:** `1 + round(254 · sqrt(min(rms / 0.5, 1)))`,
   and 0 means "not known". No scaling per song, so a quiet song has low bars. Price: very quiet
   recordings look flat; scaling by the stream's replay gain would be the next step.
7. ★ **Dragging seeks when the mouse button is let go**, as `drag_seek` does in the main view
   (src/app/pieces/player.rs:432–461). While dragging, the timeline shows the place. Each seek of a
   stream rebuilds the deck and may fetch. Price: no sound follows the drag.
8. **Seeking into another song uses `resume`.** `load_current` starts a song at `resume`'s place if the
   id matches (src/app.rs:1668), and `AudioCmd::Load` carries `start_at` (src/app.rs:1333). In a jam,
   `Op::PlayEntry` already has `pos` (src/app/jam.rs:368–372).
9. **The axis is the play order:** the song before the current one, the current one, then
   `upcoming()` up to 150 (src/app.rs:1508, src/app/pieces/queue.rs). With shuffle it follows
   `shuffle_order`. Repeat does not wrap the axis around, as the queue panel does not today.
10. **Queue zoom.** `0.936 · width` shows the nine songs (one before, current, seven after), each
    counted with at most 600 s so that a mix does not shrink the others to slivers, and the queue zoom
    is at most 0.53 times the song zoom. A song without a length counts as 180 s everywhere on the
    axis and is drawn as a thin line.
11. ★ **Two drags on the queue level.** The spec says both "the playhead follows the mouse" and
    "dragging moves the row sideways". On the waveform a drag seeks. On the covers a drag moves the
    row. A horizontal wheel moves the row too; the vertical wheel zooms on every level. After a drag
    the row stays for 4 s without pointer movement over it, then glides back at 5/s.
12. **The level is a wish.** A view opened normally is on "automatic": Lyrics if the song has timed
    lyrics, else Song, decided again when lyrics arrive or the song changes. A button or the wheel sets
    the wish. A wish for Lyrics falls back to Song for songs without timed lyrics, and the wheel stops
    at Song there. Each opening starts on automatic; the queue button opens on Queue. The zoom starts
    at Song and glides to its goal, as in the mockup.
13. **Theme rules.** `relief`, `timeline` and `levels` are for `[detail]` only, each at most once in a
    drawing. A drawing with a `timeline` needs `levels`. Price: a theme author must place three small
    buttons; in return no menu entries for the levels are needed.
14. **The drawer tab reads "Text"** instead of "Lyrics" in a view with `levels`, because "Lyrics" is a
    level there. The spec names the buttons "Text" and "Credits".
15. **Lyrics are rebuilt when their content changes,** not only when the song does. `set_timed_lines`
    looks at the song alone today (src/app/pieces/detail.rs:165–172), so lines from a second source
    would never show. A counter that `Ev::Lyrics` raises (src/app.rs:1075–1079) is part of the key.
    This also reaches the lyrics column of the other themes.
16. **Words are laid out at one size per song and scaled as triangles.** Line mode does not depend on
    the zoom at all, only its opacity does. Word mode scales the triangles of each word by
    `zoom / lyrics zoom` in both directions while zooming, and by the word's stretch in `x`. The
    visible words are tessellated anew each frame (about twenty); nothing is cached across a change of
    the font texture. The smallest size is 9 points; a line that is still too long is cut off at the
    window's edge.
17. **The relief draws one cover at a time** into a multisampled target as large as the largest cover
    box in view, at most 2.4 million pixels (about 86 MB with depth and four samples). A larger box is
    drawn smaller and stretched, which only reaches windows of 4K size. Price: a slightly softer
    relief there.
18. ★ **The relief steps down by itself.** Three rungs: 88 blocks with 4× multisampling, 44 blocks
    with it, 44 without. While the window has `Sight::Full` and frames are asked for 1/60 s apart, a
    median gap above 22 ms over 120 frames moves one rung down. Late frames can have another cause,
    such as a build on all cores, so an opening of the detail view at least 5 minutes after the step
    tries the higher rung again. If that one is too slow again within 10 seconds, the wait doubles, up
    to an hour; a weak card then stutters for two seconds a few times a day. If the target is
    incomplete or OpenGL reports an error, the next rung is tried and stays until the window is opened
    anew; after the last one the cover is flat. Price: a 30 Hz screen gets 44 blocks and tries 88 now
    and then.
19. **Shaders are compiled when a theme with a `relief` is first drawn,** in the main view, so the
    opening does not start with a stutter.
20. **Calm slows the timeline's frames to its speed.** With Calm only the timeline moves. A frame is
    due when it has moved one pixel, between 1/60 s and 1/4 s apart. On the Song level that is a few
    frames per second instead of 60.
21. **`cover3d` gets the real frame time.** src/cover3d.rs:296 uses `stable_dt`, which is 1/60 s after
    every timed redraw. A custom theme can now have a cover with effects in a view that sets a least
    gap. The line becomes `ui::glide_time` and its `request_repaint()` becomes `ui::repaint_in`. In
    Glass this changes nothing while the window is seen and slows the redraws of a hidden one.
22. **Integrated graphics.** This machine has only the RTX 4090 switched on. What is judged without
    one: correctness on Mesa's software renderer (stricter GLSL than NVIDIA's, framebuffer
    completeness, both rungs), and the arithmetic (232,000 vertices per frame, 0.6 to 1.6 million
    multisampled pixels). What needs one: the real frame time. That measurement holds nothing up. It
    can be done at any time before the pull request of Part A, on the processor's Radeon if it is
    switched on by then. If it is not, Task 11 skips it without asking and the pull request says that
    decision 18 is untested on real hardware.
23. **Demo mode** has made-up waveforms for every song and made-up word times for its lyrics;
    `OXYTIDE_DEMO_LYRICS=lines` drops the word times so that pictures of the line mode can be taken.
    With `OXYTIDE_DEMO_STREAM` the loader reads the local test stream like a real one.
24. **What the relief does not do.** Animated covers, the reflection, the foil sheen and the cover
    effect belong to `cover` with `effects`. The relief shows the still cover. A song without a cover
    gets the placeholder the cover element uses, as a relief of one colour.
25. ★ **Playback goes first.** The app hears how far a stream is ahead only while paused
    (`AudioEv::Buffered`, src/audio/mod.rs:729–746), and the ring between decoder and sound card holds
    one to two seconds (src/audio/mod.rs:414–415), too little to warn in time. The signal is the
    stream reader's window: it fetches until it is `AHEAD` = 4 MiB beyond the decoder
    (src/audio/stream.rs:19, 397) and stays there in normal play. Playback is "fed" once every deck,
    the playing one and a preloaded one, has 3 MiB ahead or its whole stream, and no longer fed when
    one of them falls below 2 MiB. Saved songs are always fed. The loader starts only while playback
    is fed and is stopped, connection included, when it is not. The song stays wanted; after three
    such stops it is left alone for this run. Price: on a line that hovers around the limit, up to
    three part downloads of at most 2.7 MB are thrown away per song.

## What changes outside Flood

- `AudioEv::Envelope` is sent in every theme. It does not wake a hidden window (it joins the quiet
  events at src/audio/mod.rs:218).
- Lyrics that arrive a second time for the same song replace the first ones in every theme
  (decision 15).
- `cover3d` moves by measured time (decision 21).
- Theme files may use `relief`, `timeline`, `levels` and `playhead`. Until now they were refused with
  "needs a newer version of Oxytide" (src/theme/read.rs:149, src/theme/reader.rs:20).
- `model::Lyrics` and `lyrics::Line` get word times. No source fills them.
- The setting *Waveform of the whole song* is shown in every theme (Part C).
- `sight::pace`, the 16 ms rule for today's player (src/app.rs:5156) and the queue panel are not
  touched for other themes.

## Review Focus

1. The song changes while the mouse button is down on the timeline (gapless change, a jam, the end of
   the queue). Expected: the drag ends and nothing is sought in the new song. Task 8,
   `a_drag_does_not_outlive_its_song`.
2. The queue changes between pressing and letting go on a cover (a jam member removes a song, radio
   appends). Expected: only the song that was pointed at is played or removed, or nothing. Task 12,
   `a_click_never_reaches_another_song_than_the_one_pressed`.
3. A song without a length, or with another length than the track says. Expected: finite zoom, a thin
   line, no panic, no request. Task 4, `a_song_without_a_length_has_a_place_on_the_axis`.
4. The window is hidden or closed to the tray while a waveform loads or the view opens. Expected: the
   load stops, nothing is asked for while hidden, the view is simply open when the window returns.
   Task 17, `nothing_is_loaded_for_a_hidden_window`; Task 10, `a_window_opened_again_shows_the_view_at_rest`.
5. The multisampled target fails after it has worked (resize to 4K, lost memory). Expected: a lower
   rung or a flat cover in the next frame, never a hole. Task 6, `a_failed_target_steps_down_and_then_stands_flat`.

## Files

| File | Job | Tasks |
|------|-----|-------|
| `src/theme/parts.rs`, `read.rs`, `reader.rs` | The three elements, `playhead`, their rules | 1 |
| `src/envelope.rs` (new) | Loudness values of songs: type, meter, store; later the loader | 2, 16 |
| `src/audio/decode.rs`, `src/audio/mod.rs` | Meter in the decode job, `AudioEv::Envelope` | 3 |
| `src/audio/stream.rs`, `src/audio/mod.rs` | How far a stream is ahead, `AudioEv::Fed` | 16 |
| `src/timeline.rs` (new) | Axis, zoom, playhead, bars, what lies under a point. No egui `Ui`. | 4 |
| `src/lyrics.rs`, `src/model.rs` | Word times, the ribbon of lines, the placing of words | 5 |
| `src/relief.rs` (new) | Block heights, rings, stance of the covers, rungs, target size | 6 |
| `src/relief_gl.rs` (new) | Program, target, drawing; the pattern of `src/flood_gl.rs` | 6 |
| `src/app/pieces/stage.rs` (new) | `Stage`: the state of the detail view that belongs to the window | 7–10 |
| `src/app/pieces/relief.rs` (new) | `piece_relief` | 7 |
| `src/app/pieces/timeline.rs` (new) | `piece_timeline`, `piece_levels` | 8 |
| `src/app/pieces/opening.rs` (new) | The opening and its curtains | 10 |
| `src/app/pieces/queue_level.rs` (new) | What the covers and the row do on the queue level | 12, 13 |
| `src/theme/flood.toml` | `[detail]` | 9 |
| `src/app.rs`, `src/app/pieces/mod.rs`, `detail.rs`, `drawer.rs`, `more.rs` | Wiring, pacing, `FUNCTIONS` | 7–14, 17 |
| `src/cover3d.rs` | Line 296 | 9 |
| `src/demo.rs` | Made-up waveforms and word times, the loader's command | 5, 8, 15 |
| `src/tidal.rs`, `src/net.rs` | `envelope_info`, `Cmd::ResolveEnvelope` | 15 |
| `src/config.rs`, `src/app/settings_view.rs` | The setting | 17 |
| `API.md`, `README.md`, the spec | Elements, what a design leaves out, numbers measured | 11, 14, 18 |

---

# Part A: relief and timeline

### Task 1: The theme words

**Files:** Modify `src/theme/parts.rs`, `src/theme/read.rs`, `src/theme/reader.rs`,
`src/app/pieces/mod.rs` (the `match` in `draw_piece`, lines 479–510, and `measure`, 513–547).

**Interfaces:**
- Produces: `Element::{Relief, Timeline, Levels}` in the `words!` list (src/theme/parts.rs);
  `Options::Timeline { playhead: f32 }`, the playhead's share of the width, `0.34` if left out, read
  from `playhead = "34%"`, allowed from 20 % to 50 %; `Drawing::has(Element) -> bool` if no such helper
  exists (`has(drawing, &|piece| …)` at src/app/pieces/mod.rs:150 is the present form).
- Until Tasks 7 and 8, `draw_piece` draws `relief` as `piece_cover` without effects and leaves
  `timeline` and `levels` empty. `relief` belongs to `reaches_beyond_itself` and is drawn before the
  other pieces of its view, so it lies below them.

- [ ] **Tests** in `src/theme/read.rs`:
  - `the_detail_view_takes_relief_timeline_and_levels`: a `[detail]` with all three reads; `playhead`
    left out gives 0.34, `"25%"` gives 0.25.
  - `the_new_elements_are_refused_in_main`: each of them in `[main]` gives
    `line N: "relief" belongs to [detail]` (the wording `tabs` and `close` get at read.rs:618).
  - `a_timeline_needs_levels`: a wide or narrow drawing with `timeline` and without `levels` gives
    `line N: a "timeline" needs "levels" in the same drawing`.
  - `each_of_them_only_once`: two `relief` cells that are not one area are refused.
  - `the_playhead_stays_between_a_fifth_and_a_half`: `"10%"`, `"60%"`, `"34"` and `34` are refused with
    the line.
  - Change the test at read.rs:1377 so that the three words and `playhead` are no longer "newer
    version" words; `format = 3` still is.
- [ ] Run them, see them fail.
- [ ] Implement. Empty `LATER_ELEMENTS` and `LATER_KEYS` stay as empty lists with their check.
- [ ] Run everything. Commit: `feat(theme): read relief, timeline and levels`.

### Task 2: Loudness values and where they are kept

**Files:** Create `src/envelope.rs`; modify `src/main.rs` (the module list).

**Interfaces:**
- Produces:
  ```rust
  pub const PER_SECOND: usize = 100;
  pub const FULL: f32 = 0.5;
  pub const SONGS: usize = 200;
  pub const BYTES: usize = 8 * 1024 * 1024;

  /// 0 where the loudness is not known, else 1..=255.
  pub fn value(rms: f32) -> u8;
  /// From a stored value to the share of the height, 0 to 1.
  pub fn share(value: u8) -> f32;

  pub struct Meter { /* rate, running sum, frames in the present window, place of the next value */ }
  impl Meter {
      pub fn new(rate: u32, start: f64) -> Self;
      /// Interleaved stereo.
      pub fn push(&mut self, stereo: &[f32]);
      /// The values finished since the last call and the second the first one begins at.
      pub fn take(&mut self) -> Option<(f64, Vec<u8>)>;
  }

  #[derive(Default)]
  pub struct Envelope { /* values, is_whole */ }
  impl Envelope {
      pub fn put(&mut self, from: f64, values: &[u8]);
      pub fn whole(values: Vec<u8>) -> Self;
      pub fn is_whole(&self) -> bool;
      /// The mean share of the known values between two seconds, or `None` if none is known.
      pub fn level(&self, from: f64, to: f64) -> Option<f32>;
      /// The second up to which everything from the start is known.
      pub fn known_to(&self) -> f64;
  }

  #[derive(Default)]
  pub struct Store { /* by song id, with the order of use */ }
  impl Store {
      pub fn get(&mut self, song: u64) -> Option<&Envelope>;
      pub fn has_whole(&self, song: u64) -> bool;
      pub fn put(&mut self, song: u64, from: f64, values: &[u8]);
      pub fn set_whole(&mut self, song: u64, envelope: Envelope);
  }
  ```
- A whole envelope is never overwritten by pieces. `put` beyond 24 hours or with a time that is not a
  number does nothing. The store drops the song used longest ago when it holds more than `SONGS` or
  more than `BYTES`, never the one just written.

- [ ] **Tests** in `src/envelope.rs`:
  - `silence_is_known_and_low`: `value(0.0) == 1`, `value(0.5) == 255`, `value(2.0) == 255`,
    `value(f32::NAN) == 1`; `share(0) == 0.0`.
  - `a_meter_gives_a_hundred_values_a_second`: one second of a sine of amplitude 0.5 at 44,100 Hz gives
    100 values of `value(0.3536)` ± 1, starting at `start`; 48,000 and 96,000 Hz too.
  - `a_meter_that_starts_inside_the_song_says_where`: `Meter::new(44_100, 12.34)` gives its first piece
    at 12.34 s, and `put` lands it at index 1234.
  - `pieces_join_and_gaps_stay_unknown`: pieces at 0–2 s and 10–12 s; `level(4.0, 5.0)` is `None`,
    `level(1.0, 11.0)` is the mean of the known ones, `known_to()` is 2.0.
  - `a_whole_envelope_is_not_overwritten`.
  - `the_store_forgets_the_song_used_longest_ago`: 201 songs, the first is gone, a `get` in between
    saves a song; one envelope of 9 MiB is kept alone.
  - `times_that_are_no_numbers_do_nothing`.
- [ ] Run, fail, implement, run everything.
- [ ] Commit: `feat(envelope): keep the loudness of songs`.

### Task 3: The waveform of the playing song

**Files:** Modify `src/audio/decode.rs` (the loop at 320–368, `Status`), `src/audio/mod.rs` (`AudioEv`,
the quiet events at 218, where `Buffered` is sent at 741), `src/app.rs` (the audio events from 1170,
a field `envelopes: envelope::Store`).

**Interfaces:**
- Consumes: `envelope::{Meter, Store}`.
- Produces: `AudioEv::Envelope { track_id: u64, from: f64, values: Vec<u8> }`;
  `App::envelopes`. The decode job feeds a `Meter` with exactly the samples it hands to `out.push`
  (after `skip`, before the resampler and before volume or normalising) and passes finished pieces of
  at least one second, and the rest at the end of the stream, to the engine through `Status`. The
  engine sends them with the id of the deck's track; a preloaded deck sends too. The app's handler
  calls `envelopes.put` and nothing else.
- The meter's rate is that of the decoded packet (`decoded.spec().rate`, decode.rs:342), not the
  container's `params.sample_rate` that the job plays by (decode.rs:276). A `LOW` stream can be
  HE-AAC, where the container names 44.1 kHz and symphonia decodes the core at half of that. The loop
  goes through `fn measure(meter: &mut Option<Meter>, rate: u32, start: f64, stereo: &[f32])`, which
  makes the meter at the first packet and anew, at the second it has reached, when the rate changes.

- [ ] **Tests:**
  - `src/audio/decode.rs`, `the_decoder_measures_what_it_decodes`: `tests::wav(44_100, 3)` gives pieces
    that cover 0–3 s with the values of its tone; started at 1.5 s, the first piece begins at 1.5 s
    ± 0.01.
  - `src/audio/decode.rs`, `the_meter_goes_by_the_rate_of_the_packets`: `measure` with ten seconds of
    packets at 22,050 Hz gives 1,000 values, whatever the container said; a change to 44,100 Hz in
    the middle goes on at the right second.
  - `src/audio/mod.rs`, `loudness_does_not_wake_a_hidden_window`: `Envelope` is among the quiet events.
  - `src/app/pieces/detail.rs` tests, `what_was_heard_is_kept_for_the_song`:
    `Audio::that_says(AudioEv::Envelope { track_id: 7, from: 0.0, values: vec![9; 100] })` leaves
    `envelopes.get(7)` with `known_to() == 1.0`; a piece for a song that is not in the queue is kept
    as well (a preload can be ahead of the queue).
- [ ] Run, fail, implement, run everything.
- [ ] Live: `OXYTIDE_DEMO=1 OXYTIDE_DEMO_STREAM=<local test file>` with `RUST_LOG=debug`, one log line
  per piece at debug level; the pieces run a few seconds ahead of the position and stop at the end.
- [ ] Commit: `feat(audio): measure the loudness of what is decoded`.

### Task 4: The time axis

**Files:** Create `src/timeline.rs`; modify `src/main.rs`.

**Interfaces:**
- Consumes: `envelope::Envelope`.
- Produces:
  ```rust
  pub const NO_LENGTH: f64 = 180.0;
  pub const LONGEST_IN_QUEUE: f64 = 600.0;

  #[derive(Clone, Copy, PartialEq, Eq, Debug)]
  pub enum Level { Queue, Song, Lyrics }
  #[derive(Clone, Copy, PartialEq, Debug)]
  pub enum Wish { Auto, Level(Level), Free(f32) }

  /// A song on the axis. `start` counts from the start of the current song, so the one before it is negative.
  #[derive(Clone, Debug, PartialEq)]
  pub struct Span { pub index: usize, pub id: u64, pub start: f64, pub length: f64, pub has_length: bool }
  pub struct Axis { pub spans: Vec<Span>, pub current: usize }
  impl Axis {
      /// `songs`: place in the queue, id and length in play order; `current` is a place in `songs`.
      pub fn new(songs: &[(usize, u64, f64)], current: usize) -> Self;
      pub fn at(&self, time: f64) -> Option<(&Span, f64)>;
      pub fn ends(&self) -> (f64, f64);
      /// The seconds that the queue level shows at once.
      pub fn nine(&self) -> f64;
  }

  /// Natural logarithms of points per second.
  #[derive(Clone, Copy, Debug, PartialEq)]
  pub struct Zooms { pub queue: f32, pub song: f32, pub lyrics: f32 }
  pub fn zooms(width: f32, axis: &Axis, lyrics: Option<f32>) -> Zooms;

  pub struct Now { pub time: f64, pub is_dragged: bool, pub has_lyrics: bool, pub width: f32, pub playhead: f32 }
  #[derive(Default)]
  pub struct View { /* zoom, shown time, left end of the row, wish, time of the last row drag */ }
  impl View {
      pub fn open(&mut self, wish: Wish, zooms: Zooms);
      pub fn wish(&mut self, wish: Wish);
      pub fn wheel(&mut self, delta: f32, zooms: Zooms, has_lyrics: bool);
      /// Whether anything still glides.
      pub fn step(&mut self, dt: f32, now: &Now, axis: &Axis, zooms: Zooms) -> bool;
      pub fn level(&self, zooms: Zooms) -> Level;
      /// 0 on the queue level, 1 on the lyrics level.
      pub fn nearness(&self, zooms: Zooms) -> f32;
      pub fn far(&self, zooms: Zooms) -> f32;
      pub fn points_per_second(&self) -> f32;
      pub fn playhead_x(&self, now: &Now, zooms: Zooms) -> f32;
      pub fn x_of(&self, time: f64, now: &Now, zooms: Zooms) -> f32;
      pub fn time_at(&self, x: f32, now: &Now, zooms: Zooms) -> f64;
      pub fn move_row(&mut self, points: f32, at: f64, axis: &Axis);
      pub fn follow_song(&mut self, before: &Axis, after: &Axis);
  }

  pub struct Bar { pub x: f32, pub share: f32, pub is_played: bool, pub is_current: bool, pub is_known: bool }
  /// The bars between two `x`, for one song.
  pub fn bars(span: &Span, envelope: Option<&Envelope>, view: &View, now: &Now, zooms: Zooms, from: f32, to: f32, is_current: bool) -> Vec<Bar>;
  ```
- Values, from the mockup: the queue zoom is `ln(0.936 · width / nine)`, at most `song − 0.635`
  (0.53 times); the song zoom is `ln(0.8 · width / length)`; the lyrics zoom is `ln(235)` for line
  times, or what Task 5 computes. It is at least `song + 0.1`, so a song of a few
  seconds keeps the order of the levels. `nearness = (zoom − queue) / (lyrics − queue)` clamped to
  0..1, with `ln(235)` as the lyrics zoom of a song without lyrics;
  `far = 1 − smoothstep(0, 0.9, (zoom − queue) / (song − queue))`, which is 0 on the Song level
  whatever the queue looks like. (The mockup's `1 − smoothstep(0, 0.3, nearness)` only gets there with
  a full queue: with one song the playhead would stand at 251 instead of 490 points.) The
  playhead stands at `lerp(playhead · width, 0.032 · width + (time − row) · z, far)`, where `row` is
  the left end of the row in seconds. The zoom follows its goal at 2.6/s, the shown time follows the
  real one at 6/s (at once while dragged and when it is less than 1.5 s away), the row follows its
  place at 5/s. `wheel` changes the goal by `−delta · 0.0035`, between the queue zoom and the lyrics
  zoom + 0.4, or the song zoom without lyrics. `level` is the level nearest to the goal. Bars: every 5
  points above 60 points per second, else every 3, each `step − 1.4` wide, `share` the envelope's
  `level` over the bar's seconds.

- [ ] **Tests** in `src/timeline.rs`:
  - `the_song_before_lies_left_of_zero`: three songs of 200 s, the second current: starts −200, 0, 200.
  - `a_song_without_a_length_has_a_place_on_the_axis`: lengths 0 and NaN count as 180 s with
    `has_length == false`; every zoom is finite; an empty axis gives finite zooms too.
  - `a_mix_does_not_shrink_the_queue`: nine songs, one of an hour: `nine()` counts it as 600 s.
  - `one_song_alone_still_has_three_levels`: `queue <= song - 0.635`.
  - `the_levels_show_what_the_spec_says` at 1440 points with a song of 226 s: on Song the song is
    1152 points wide and the playhead at 489.6; on Queue the first of nine songs begins at 46.
  - `the_song_level_stands_still_for_any_queue`: on Song `far` is 0 and the playhead at 34 % for one song
    alone, for three songs, for a mix of an hour alone and among nine, with and without lyrics.
  - `the_playhead_glides_between_queue_and_song`: `playhead_x` is monotonic in the zoom between them.
  - `time_at_is_the_inverse_of_x_of` on all levels.
  - `the_zoom_glides_at_the_same_speed_at_any_frame_rate`: 60 steps of 1/60 s and 30 of 1/30 s end
    within 1 %; a step of 0.5 s does not overshoot.
  - `the_wheel_stops_at_the_song_without_lyrics`, `a_wish_for_lyrics_falls_back_to_the_song`,
    `automatic_follows_the_lyrics_when_they_arrive`.
  - `a_seek_far_away_glides_and_a_small_step_does_not`.
  - `the_row_keeps_its_song_when_the_queue_advances`: after `follow_song` the same song is at the left
    end; if that song is gone the row is at its own place.
  - `the_row_cannot_leave_the_queue`: `move_row` far both ways ends at the first and the last song.
  - `bars_know_played_and_unknown`: with an envelope known to 10 s and the time at 5 s, bars before 5 s
    are played, bars after 10 s are `!is_known`; no bar lies outside `from..to`; at most
    `(to − from) / 3 + 2` bars.
- [ ] Run, fail, implement, run everything.
- [ ] Commit: `feat(timeline): one axis for queue, song and lyrics`.

### Task 5: Lyrics on the axis

**Files:** Modify `src/model.rs` (`Lyrics`, 280–283), `src/lyrics.rs`, `src/tidal.rs` (where `Lyrics`
is built, `lyrics` at 953), `src/demo.rs` (`lyrics()`, 299–329), `src/app.rs` (`Ev::Lyrics`, 1075–1079),
`src/app/pieces/detail.rs` (`load_track_info` 118–130, `set_timed_lines` 165–172).

**Interfaces:**
- Produces:
  ```rust
  // src/model.rs
  pub struct Lyrics { pub plain: String, pub synced: Vec<(f64, String)>,
      /// Start and end of every word of a line, one list per entry of `synced`. Empty if not known.
      pub word_times: Vec<Vec<(f64, f64)>> }

  // src/lyrics.rs
  pub struct Line { pub start: f64, pub end: f64, pub words: Vec<String>, pub sung: Option<Vec<(f64, f64)>> }
  pub fn build(lyrics: &crate::model::Lyrics, duration: f64) -> Vec<Line>;
  pub const CHANGE: f64 = 0.45;
  /// How far the ribbon of lines has run at `time`. `starts[i]` is where line `i` begins on it.
  pub fn ribbon_at(lines: &[Line], starts: &[f32], time: f64) -> f32;
  pub struct Placed { pub x: f32, pub stretch: f32 }
  /// `natural`: the widths of the words; `times`: when each is sung; `space`: 0.3 of the font size.
  pub fn place(natural: &[f32], times: &[(f64, f64)], zoom: f32, space: f32) -> Vec<Placed>;
  /// The zoom in points per second and the font size for word times.
  pub fn word_fit(natural_at_100: &[f32], times: &[(f64, f64)], half_height: f32) -> (f32, f32);
  ```
  `App::lyrics_rev: u64`, raised when `self.lyrics` is set or cleared; `lyrics::View` remembers the
  one it was built from.
- `build`: a line keeps `sung` only if it has as many pairs as words, every pair is finite with
  `end >= start`, and the starts do not go backwards; otherwise the line has line times only. Word
  times are never made from line times.
- `ribbon_at`: before the first line the ribbon comes in from 6 font sizes away over `CHANGE`. Between
  lines it rests at the sung line's start and glides to the next one with `smoothstep`, beginning
  `CHANGE` before the next start, or at the sung line's own start if that is later.
- `place`: `stretch = clamp((end − start) · zoom · 0.92 / natural, 0.85, 1.3)`. With `c[i]` the sum of
  the stretched widths and spaces before word `i`, the gaps are the isotonic regression
  (pool adjacent violators) of `start[i] · zoom − c[i]`, and `x[i] = c[i] + gap[i]`.
- `word_fit`: `fit` is the 5th percentile of `(next start − start) / (natural_at_100 + 30) · 100`;
  the zoom is `half_height · 0.5 / fit` kept between 220 and 360; the font is
  `min(half_height · 0.6, zoom · fit)`.

- [ ] **Tests** in `src/lyrics.rs`:
  - `every_line_reaches_the_playhead_at_its_start`: for the demo lines and for 200 random sets,
    `ribbon_at(lines, starts, line.start) == starts[i]` to 0.01.
  - `the_ribbon_never_runs_backwards`, also with lines 0.2 s apart and two lines at the same time.
  - `a_line_stays_until_the_change_begins`: at `next.start − CHANGE` the ribbon is still at the sung
    line.
  - `a_word_starts_where_it_is_sung_if_there_is_room`: slow words have `x == start · zoom`.
  - `no_two_words_overlap_and_the_order_is_kept`: 200 random sets, among them ten words in one second:
    `x[i] + natural[i] · stretch[i] + space <= x[i + 1] + 0.01`.
  - `widths_stay_between_085_and_13`.
  - `fast_words_move_aside_by_the_least_amount`: three words that need 10 points more: the sum of
    squared moves is that of the regression, and a word far away does not move.
  - `ninety_five_of_a_hundred_words_fit_at_the_chosen_zoom`; the zoom stays within 220..=360.
  - `word_times_that_do_not_match_the_words_are_dropped`: wrong count, NaN, an end before its start.
  - `no_times_are_made_up_for_words`: `build` of lyrics without `word_times` has `sung == None` in
    every line.
  - In `src/app/pieces/detail.rs`: `lyrics_that_come_again_replace_the_first_ones`: two `Ev::Lyrics`
    for the playing song, the second with other lines: the view shows the second, and `sung` is the
    line for the present time at once.
- [ ] Run, fail, implement. `demo::lyrics()` gives every word a length of `0.18 + 0.05 · letters`
  seconds from its line's start, cut off at the next line; `OXYTIDE_DEMO_LYRICS=lines` leaves
  `word_times` empty.
- [ ] Run everything. Commit: `feat(lyrics): place lines and words on a time axis`.

### Task 6: The relief: maths and painter

**Files:** Create `src/relief.rs`, `src/relief_gl.rs`; modify `src/main.rs`. Read
`~/.cache/scratch/oxytide-probe/src/probe_gl.rs` 58–99 (`RELIEF_VS`, `RELIEF_FS`, `RELIEF_SHOW_FS`) and
its `ReliefGpu`, and `src/flood_gl.rs` 38–150 and 281–325 for the pattern.

**Interfaces:**
- Consumes: `pulse::Pulse` (`kick(ago)`, `band(band, ago)`, src/pulse.rs:129–136).
- Produces:
  ```rust
  // src/relief.rs
  pub const BLOCKS: u32 = 88;
  pub const RINGS: usize = 48;
  pub const RING_STEP: f32 = 0.016;
  pub const MOST_PIXELS: u32 = 2_400_000;
  pub fn block_height(light: f32, ring: f32, band: f32) -> f32;
  pub fn rings(pulse: &Pulse, amount: f32) -> [f32; RINGS];
  pub fn bands(pulse: &Pulse, amount: f32) -> [f32; crate::pulse::BANDS];

  #[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
  pub enum Rung { #[default] Fine, Coarse, Plain }
  impl Rung { pub fn blocks(self) -> u32; pub fn samples(self) -> i32; pub fn lower(self) -> Option<Rung>; }
  pub const RETRY: f64 = 300.0;
  pub const LONGEST_RETRY: f64 = 3600.0;
  #[derive(Default)]
  pub struct Ladder { /* rung, the best rung errors allow, the last 120 gaps, when it stepped down, the wait */ }
  impl Ladder {
      /// `None`: the cover stands flat.
      pub fn rung(&self) -> Option<Rung>;
      /// The gap before a frame that was asked for 1/60 s after the last one, at `now` seconds.
      pub fn note(&mut self, gap: f32, now: f64);
      /// The target was incomplete, or OpenGL reported an error.
      pub fn failed(&mut self);
      /// The detail view opens.
      pub fn opened(&mut self, now: f64);
  }

  #[derive(Clone, Copy, Debug, PartialEq)]
  pub struct Cover { pub center: egui::Pos2, pub size: f32, pub blocks: u32, pub pitch: f32, pub yaw: f32, pub rise: f32 }
  pub struct Scene { pub window: egui::Vec2, pub focus: f32, pub nearness: f32, pub far: f32, pub live: f32, pub mouse: egui::Vec2, pub time: f64 }
  /// Where the cover `away` places from the current one stands. `on_axis` is its place on the queue level.
  pub fn cover(scene: &Scene, away: f32, rise: f32, on_axis: Option<(f32, f32)>, rung: Rung) -> Cover;
  /// The pixels of the target for a box of this size, and how much smaller it is drawn.
  pub fn target(box_pixels: [u32; 2]) -> ([u32; 2], f32);

  // src/relief_gl.rs
  pub use crate::flood_gl::State;
  #[derive(Default)]
  pub struct Painter(/* Arc<Mutex<…>> */);
  pub struct Frame { pub covers: Vec<(Cover, egui::TextureId)>, pub rings: [f32; RINGS], pub bands: [f32; 8], pub rung: Rung }
  impl Painter {
      /// `Failed`: the shaders do not compile.
      pub fn state(&self) -> State;
      /// Whether a target was incomplete or OpenGL reported an error since the last call.
      pub fn take_failure(&self) -> bool;
      #[cfg(test)] pub fn set_state(&self, state: State);
      #[cfg(test)] pub fn fail_target(&self);
      /// Compiles the shaders in a paint callback without drawing.
      pub fn prepare(&self, painter: &egui::Painter);
      pub fn paint(&self, painter: &egui::Painter, area: egui::Rect, frame: Frame);
      /// Deletes the target; the program stays.
      pub fn free(&self, painter: &egui::Painter);
  }
  ```
- Values: `block_height = 0.03 + 0.40 · ring · (0.3 + light) + 0.36 · band · light` with the cover 2
  wide; `rings[i] = kick(i · RING_STEP) · amount`; the ring of a block is `int(r · 46)` with
  `r = length(uv − 0.5) · 1.414`; the band is `int(light · 8)`; the gap between blocks is
  `mix(1, 0.9, rise)`; tops are `1 + height · 0.9` as bright, left sides 0.62, fronts 0.4. Stance:
  `tilt = max(live, far · 0.85)`, `pitch = tilt · (0.84 + mouse.y · 0.1)`,
  `yaw = tilt · lerp(0.5 + mouse.x · 0.32 + sin(time · 0.13) · 0.1, 0.42, far)`. Size of the current
  cover: `min(0.57 · height, 0.42 · width) · lerp(0.84, 1, rise)`; a neighbour is a quarter smaller.
  Centre: `0.365 · height` of the window, `0.45` on the queue level; a neighbour stands
  `away · width · lerp(0.62, 0.95, smoothstep(0.35, 1, nearness))` beside it. On the queue level a
  cover stands over the middle of its song, `min(0.92 · its width, 0.34 · height)` large. A cover has
  `blocks` of the rung if `rise > 0.02`, else 2. Shader zoom `3.4 · size / height / lerp(1, 1.16, tilt)`,
  camera at `3.4`.
- The painter follows `flood_gl`: state per window, every error said once in the log, `let_go` after
  each draw, `check` before and after. Each cover is drawn into the target at its origin with its own
  viewport, resolved and drawn into the window with premultiplied blending, with framebuffer, viewport
  and scissor put back as egui had them. An incomplete target or an OpenGL error in a frame draws
  nothing, is noted for `take_failure` and asks for a redraw.
- The ladder: a median of the last 120 gaps above 22 ms moves one rung down, not below `Plain`, and
  forgets the gaps. `opened` moves one rung up if late frames and not an error put it down and
  `RETRY` has passed since; a step down within 10 s of such an opening doubles the wait, up to
  `LONGEST_RETRY`, and a rung that holds for 10 s sets it back to `RETRY`. `failed` moves one rung
  down for good, and below `Plain` the rung is `None`. A gap above 0.2 s is a pause and does not
  count.
  A program that fails to link deletes its shaders (the leak at src/cover3d.rs:1438 is the example of
  what not to copy). Headers come from `cover3d::shader_header` (src/cover3d.rs:1418).

- [ ] **Tests:**
  - `src/relief.rs`: `blocks_follow_the_spec` (`block_height(0, 0, 0) == 0.03`,
    `block_height(1, 1, 1) == 0.91`); `the_rings_run_outwards_over_077_seconds` (a kick 0.4 s ago is
    loudest in ring 25); `calm_leaves_the_blocks_at_rest` (`amount` 0 gives zeros);
    `a_paused_cover_stands_flat` (`live` 0 and `far` 0 give pitch and yaw 0);
    `neighbours_stand_mostly_outside_the_window` (on Song and Lyrics the cover one place away shows
    less than half of itself at 1440 × 900);
    `the_relief_fits_low_and_narrow_windows` (480 × 300, 300 × 900, 1800 × 640: size > 0 and at most
    `min(0.57 h, 0.42 w)`);
    `the_target_is_never_larger_than_allowed` (4,000 × 3,000 gives at most `MOST_PIXELS` with the same
    proportions; 800 × 600 is unchanged; a side of 0 gives `[1, 1]`);
    `late_frames_step_down_once` (120 gaps of 30 ms give `Coarse`, 240 more give `Plain` and never
    `None`; 16.7 ms and 20 ms change nothing; one gap of 2 s among good ones does not count);
    `a_busy_moment_does_not_cost_the_blocks_for_the_day` (late at 0 s: `Coarse`; `opened` at 100 s:
    `Coarse`; at 301 s: `Fine`, and it stays with good frames);
    `a_weak_card_is_tried_less_and_less_often` (late again within 10 s of each retry: the retries
    come after 300, 600, 1,200, 2,400, 3,600 and 3,600 s);
    `a_failed_target_steps_down_and_then_stands_flat` (three `failed` go `Coarse`, `Plain`, `None`,
    and no `opened` an hour later moves it up).
  - `src/relief_gl.rs`: `a_new_painter_is_untried`; `a_failure_is_told_once` (with `fail_target`,
    `take_failure` is `true` once).
- [ ] Run, fail, implement, run everything.
- [ ] Commit: `feat(relief): the cover as blocks that move with the music`.

### Task 7: The relief in the view

**Files:** Create `src/app/pieces/stage.rs`, `src/app/pieces/relief.rs`; modify
`src/app/pieces/mod.rs` (`draw_piece`, the module list), `src/app.rs` (field `stage: pieces::Stage`,
`detach` at 2774–2799, `prefetch_covers` at 2365–2374).

**Interfaces:**
- Consumes: Tasks 1 and 6; `Pulse`; `self.cfg.motion` and `design.motion` as `step_flood` turns them
  into an amount (src/app/pieces/flooded.rs:85–113); `piece_cover` and `load_cover`
  (src/app/pieces/player.rs:35, 60).
- Produces:
  ```rust
  // src/app/pieces/stage.rs
  #[derive(Default)]
  pub struct Stage {
      pub painter: relief_gl::Painter,
      pub ladder: relief::Ladder,
      pub live: f32,
      pub mouse: egui::Vec2,
      pub focus: f32,
      pub rise: std::collections::HashMap<u64, f32>,
      pub view: timeline::View,
      /// Whether the detail view asked for the next frame at once.
      pub moves: bool,
      /// The pass in which it was last drawn.
      pub pass: u64,
  }
  impl App { pub(super) fn piece_relief(&mut self, ui: &mut egui::Ui, piece: &Piece); }
  ```
- `piece_relief`: `live` follows "plays and is not finished" at 3.2/s, `mouse` the pointer's place in
  the window (−1 to 1) at 4/s, `focus` the current place at 5/s, `rise` of the current song follows
  `live` at 3.6/s and that of the others 0. If the stage was not drawn in the last pass, the followers
  start at their goals and `ladder.opened` is called. `ladder.note` gets the frame's gap while the
  sight is `Full` and the frame before asked for this one at once; `painter.take_failure()` leads to
  `ladder.failed()`. The centre is measured on the window, not on the element's area. A click on
  the current cover's box calls `toggle_play`; it is one `ui.interact` with an id of the song. With
  `painter.state() == Failed`, a ladder without a rung or a cover that has not loaded, the element is `piece_cover` without
  effects. `stage.moves` is set while a follower is further than 0.004 from its goal or
  `live > 0.004` with an amount above 0. `prefetch_covers` asks for the 750-pixel cover of the next
  song for this view too. `detach` puts `Stage::default()` in place. When the detail view is not
  drawn, `tidy_flood`'s neighbour `tidy_stage` calls `painter.free`.
- Until Task 8 the timeline's nearness is taken as 1.

- [ ] **Tests** in `src/app/pieces/relief.rs`, with `detailed("relief")` like the helper at
  src/app/pieces/detail.rs:343 and `painter.set_state(State::Works)`:
  - `the_relief_is_one_callback_centred_on_the_window`: one paint callback whose centre is at 36.5 %
    of the window's height, also when the element's row begins at 200.
  - `a_click_on_the_relief_plays_or_pauses`.
  - `without_shaders_the_cover_stands_flat`: with `Failed` there is no callback and the cover's texture
    is drawn in the area.
  - `a_paused_relief_comes_to_rest`: after `after_seconds(3)` paused, `Drawn::repaint` is at least
    `ui::IDLE_REPAINT`.
  - `calm_only_turns_with_the_mouse`: with `Motion::Calm` and music, no repaint is asked for until the
    pointer moves.
  - `nothing_of_the_relief_moves_in_a_hidden_window`: joins the list in
    `nothing_moves_in_a_hidden_window_while_music_plays` (src/app/sight.rs).
  - `a_window_opened_again_has_a_new_painter`: after `detach` the state is `Untried`.
- [ ] Run, fail, implement, run everything.
- [ ] Pictures: debug build, `OXYTIDE_SHOT_THEME` with a test theme whose `[detail]` is one `relief`,
  at 1440 × 900, 960 × 600 and 480 × 300 at 200 %, playing and paused, through
  `~/.cache/scratch/format/step4/headless-shots.sh`. The blocks have the cover's colours, the edges
  are smooth, nothing of the window around the box is touched.
- [ ] Commit: `feat(ui): draw the relief in the detail view`.

### Task 8: The timeline in the view

**Files:** Create `src/app/pieces/timeline.rs`; modify `src/app/pieces/mod.rs`, `src/app.rs`
(`queue_jump_to`, an `axis` helper beside `upcoming` at 1508), `src/app/jam.rs` (`jam_jump_to` beside
`jam_jump` at 368), `src/app/pieces/detail.rs` (`piece_tabs`, 45–57), `src/demo.rs`.

**Interfaces:**
- Consumes: Tasks 2–5; `Stage::view`; `lyric_time` (src/app/pieces/detail.rs:227–234); `start_scrub`,
  `can_seek`, `forget_scrub_of_another_song` (src/app/pieces/player.rs:407–429); `large_text`
  (`limited`, src/app/pieces/large_text.rs:256) and `settle_fonts` (src/app/pieces/mod.rs:354).
- Produces:
  ```rust
  impl App {
      /// Place in the queue, id and length of the song before, the current one and up to 150 after it.
      pub(in crate::app) fn axis(&self) -> timeline::Axis;
      /// Plays the song at `idx` from `at` seconds.
      pub(in crate::app) fn queue_jump_to(&mut self, idx: usize, at: f64);
      pub(super) fn piece_timeline(&mut self, ui: &mut egui::Ui, piece: &Piece, playhead: f32);
      pub(super) fn piece_levels(&mut self, ui: &mut egui::Ui);
  }
  pub fn demo::envelope(song: u64, seconds: f64) -> envelope::Envelope;
  ```
- When the stage was not drawn in the last pass, the view opens: `view.open(Wish::Auto, zooms)`.
- The time on the axis is `position + min(position_at.elapsed(), 0.6)` while playing and not loading,
  and the dragged place while dragging. Lyrics are shifted by `lyric_time() − that time`.
- Drawing, in the element's area, values from the mockup with `H` the window's height: half height
  `H · lerp(0.135, 0.105, far)`; a band of `#00000038` behind each song with a gap of 2; bars as one
  `egui::Mesh`, `light` for the current song and `mid` for the others (`accent` and `text_dim` in a
  theme without a duo), opacity 0.9 played and 0.38 ahead, times `lerp(1, 0.5, smoothstep(0.55, 0.8,
  nearness))` for the current song; a bar is `max(1, min(0.94, share · 0.74 + bump) · half)` high,
  where `bump = live · kick · 0.25 · (1 − distance / 70)` within 70 points of the playhead and 0 with
  Calm; where nothing is known, a line 1.5 high in the same colour, and on the queue level
  (`far > 0.5`) only the band. The playhead is white, 3 wide, 12 beyond the band at both ends, with
  the time 9 to its right at 15 points. On the queue level each song's title stands below its band, at
  most 15 points, cut to its width, with opacity `far`.
- Lyrics: opacity `smoothstep(0.55, 0.78, nearness)`. Line times: font
  `min(half · 0.62, 0.62 · width · font / widest line)`, in steps of 4 points down to 12 and then 9,
  through `large_text.limited`; the ribbon's gap between lines is 1.5 font sizes; a line begins at
  `playhead + 14 + (starts[i] − ribbon_at(…))`, baseline `0.34` of a font size below the middle;
  the sung line in `light`, sung ones white at 28 %, coming ones white at 50 %. Word times: font and
  zoom from `word_fit`, positions from `place`, each word's triangles scaled as decision 16 says, the
  part left of the playhead in `light` and the rest white (two clip rectangles). The layout is made
  again only when the song, `lyrics_rev`, the window's height step or the font texture change.
- The mouse on the waveform, one `ui.interact` with click and drag: a click seeks to `time_at(x)`,
  in the current song with `seek`, in another with `queue_jump_to`; places are kept within
  `0..=length − 0.5`. A drag starts beyond egui's `max_click_dist`. On Song and Lyrics the place is
  `from − moved / z`, on Queue `time_at(pointer)`, both kept within `axis.ends()`. It sets `scrubbing`
  and `scrub` (clamped to the current song) and remembers the song's id; on release it seeks as a
  click does; Esc or a change of the current song ends it without seeking. The wheel over the element
  calls `view.wheel` and is taken from the page. Nothing happens while `!can_seek()`.
- `piece_levels`: `ui::segmented` (as `piece_tabs` uses, detail.rs:51) with "Queue", "Song", "Lyrics";
  the pressed one is `view.level`; "Lyrics" is disabled without timed lyrics, with the hover text
  "This song has no timed lyrics". In a view with `levels` the drawer tab reads "Text".
- `queue_jump_to` sets `resume = Some((id, at))` and calls `queue_jump`; in a jam it sends
  `Op::PlayEntry { entry, pos: at, play: true }`.
- In the silent demo, `piece_timeline` reads `demo::envelope` instead of the store.

- [ ] **Tests** in `src/app/pieces/timeline.rs`, with `detailed` of a view of `relief`, `timeline`,
  `levels`:
  - `a_click_seeks_in_the_song`: on Song at 1440 points and 226 s, a click 115.2 points right of the
    playhead sends `AudioCmd::Seek` near `position + 22.6`.
  - `a_click_on_the_next_song_starts_it_there`: on Queue, a click in the next song's band at a third
    of its width sets `queue_index` and loads with `start_at` near a third of its length.
  - `a_drag_seeks_when_let_go_and_not_before`.
  - `a_drag_does_not_outlive_its_song`: `AudioEv::Started { auto: true, .. }` during a drag; letting go
    sends no seek and `scrubbing` is false.
  - `a_drag_across_the_end_starts_the_next_song`: on Lyrics, dragged 3 s past the end.
  - `a_gapless_change_moves_on_without_a_jump`: `AudioEv::Started { auto: true, .. }` at the end of a
    song: the playhead keeps its place on Song, and the bars move by less than a frame's way.
  - `escape_ends_a_drag_without_seeking`.
  - `the_axis_follows_the_shuffled_order`, `the_axis_shows_at_most_150_songs_after_the_current_one`,
    `the_axis_of_one_song_has_no_neighbours`.
  - `the_view_opens_on_lyrics_if_the_song_has_timed_ones` and
    `lyrics_that_arrive_later_move_an_untouched_view_there`; `a_chosen_level_stays`.
  - `the_lyrics_level_is_greyed_out_without_timed_lyrics`.
  - `the_sung_line_begins_at_the_playhead`: 14 points right of it at the line's start.
  - `the_lyrics_follow_the_offset_from_the_settings`: `lyric_offset_ms = 500` moves the line change
    half a second.
  - `what_was_heard_is_drawn_and_the_rest_is_a_line`.
  - `the_wheel_zooms_and_does_not_scroll_anything_else`.
  - `a_song_that_ended_leaves_the_playhead_at_its_end`: after `stop_at_end` nothing moves.
  - `seeking_goes_to_the_room_in_a_jam`: with the helper `in_jam` (src/app/jam.rs:873) a click sends
    `Op::Seek`, and one in another song `Op::PlayEntry` with its `pos`.
  - `the_text_size_changes_only_with_song_lyrics_or_height`: 300 frames of one song show one size.
- [ ] Run, fail, implement, run everything.
- [ ] Pictures of the three levels in the demo, with word times and with `OXYTIDE_DEMO_LYRICS=lines`,
  at the three window sizes of Task 7. Compare with the mockup's variants B and D by eye.
- [ ] Commit: `feat(ui): draw the timeline with its three levels`.

### Task 9: Flood's detail view

**Files:** Modify `src/theme/flood.toml`, `src/app.rs` (`draw`, 4923–5166: the least gap and the last
interval at 5154–5165), `src/app/pieces/mod.rs` (`draw_view`, `settle_fonts`), `src/app/pieces/drawer.rs`
(`FUNCTIONS`, 283–461, and its two tests), `src/cover3d.rs:296`, `src/app/sight.rs` (tests).

**Interfaces:**
- Consumes: Tasks 1, 7, 8; `sight::pace(sight, is_detail, moves)`; `ui::set_least_gap`.
- Produces: Flood's `[detail]`, in the syntax `[main]` uses for groups and narrow drawings:
  ```toml
  [detail]
  background = "dark"
  padding = ["4vh", "3.2vw", "14", "3.2vw"]
  columns = ["1fr", "auto", "auto", "auto"]
  column_gap = 10
  rows = ["clamp(44, 10vh, 96)", "1fr", "27vh", "60"]
  layout = """
  names    tabs     levels   close
  relief   relief   relief   relief
  timeline timeline timeline timeline
  controls controls controls controls
  """
  # names: title (display, 34, light) above artist (17)
  # tabs: style = "drawer"; timeline: playhead = "34%"
  # controls: the buttons and style of [main], with "queue"
  # narrow, below 640: "title levels close" over relief, timeline, controls; rows 44, 1fr, 27vh, 48
  ```
- A view with a `relief` or `timeline` sets the least gap to `pace(sight, true, true)` and ends the
  frame with `pace(sight, true, stage.moves)`, or with decision 20's gap when Calm leaves only the
  timeline moving. Paused and settled it ends with 500 ms. A song that plays keeps the timeline
  moving. `Stage::moves` is cleared at the start of each frame.
- What today's player can do, and where it is in Flood after this task. `FUNCTIONS` gets a way for
  each line that changed, and both of its tests run at 1440 × 900, 960 × 600, 700 × 500 and 480 × 300:

  | Today (Glass's detail view, which Flood shows until now) | In Flood |
  |---|---|
  | Close: button, Esc, F | `close`, Esc, F |
  | Home, search, settings in the top row | The "…" menu of `controls`, as for any view without them |
  | Play, pause, previous, next, shuffle, repeat, like, volume, mute | `controls` |
  | Seek bar, arrow keys | Click and drag on the timeline; the arrow keys |
  | Position and length | The time at the playhead (the length is in the main view) |
  | Title opens the album, artist opens their page | `title`, `artist` |
  | The lyrics column with a click on a line | "Text" in the drawer; below 640 points *Lyrics* in the "…" menu |
  | Credits | "Credits" in the drawer; below 640 points in the "…" menu |
  | The cover with tilt, reflection, sheen, effect and animation | The relief (decision 24) |
  | The song's menu | *Song* in the "…" menu |
  | The queue | The queue button opens the drawer (until Part B) |

- [ ] **Tests:**
  - `src/theme/read.rs`: `flood_has_its_own_detail_view` (it has `relief`, `timeline`, `levels`,
    `close`, `controls`, in the wide and the narrow drawing); the layout tests that run over the
    shipped themes take in Flood's detail at 480 × 300 to 3840 × 2160 with no area of zero size.
  - `src/app/pieces/drawer.rs`: `nothing_is_lost_in_flood` and `the_smallest_theme_reaches_everything`
    pass with the changed `FUNCTIONS`; new entries "a place in the song with the mouse" and "a place
    in the next song".
  - `src/app/sight.rs`: `the_detail_view_draws_60_frames_with_focus_and_30_without`,
    `a_paused_detail_view_wakes_twice_a_second`, `calm_draws_the_song_level_a_few_times_a_second`
    (gap between 1/60 and 1/4 s, and 1/60 s on the lyrics level).
  - `src/app/pieces/detail.rs`: `glass_keeps_its_player` (Glass's detail has no callback of the relief
    and asks for 16 ms as before); `a_theme_change_keeps_the_view_open`; `signing_out_closes_it`.
  - `src/cover3d.rs`: `the_cover_tilts_as_fast_at_30_frames_as_at_60`.
- [ ] Run, fail, implement, run everything.
- [ ] Commit: `feat(flood): a detail view of relief and timeline`.

### Task 10: The opening

**Files:** Create `src/app/pieces/opening.rs`; modify `src/app.rs` (`draw`, `shown_view` at 2991,
`tidy_flood`'s call at 4902–4910), `src/app/pieces/mod.rs` (`draw_view`, after `paint_flood` at 247),
`src/app/pieces/flooded.rs` (`step_flood` without painting), `src/flood_gl.rs` (`Painter`).

**Interfaces:**
- Consumes: `flood_gl::Painter::{keep, can_keep, free_page}` (src/flood_gl.rs:77–129),
  `flood::{Tide, Edge}`. The wall's `curtain` knows one edge (src/flood_gl.rs:449–459, 596–601). Two
  of them cannot draw "between two edges" while the edges wave more than the opening is wide, so the
  opening gets a draw of its own.
- Produces: `Stage::opening: Opening`, and
  ```rust
  // src/app/pieces/opening.rs
  #[derive(Clone, Copy, PartialEq, Eq, Debug)]
  pub enum Live { Main, Detail }
  #[derive(Default)]
  pub struct Opening { /* now, goal, which view the copy shows, the front when it began */ }
  impl Opening {
      pub fn step(&mut self, dt: f32) -> bool;
      /// The left and right edge of the opening: `front`, `wobble` (129 values around 0), `width`.
      pub fn edges(&self, front: f32, wobble: &Edge, width: f32) -> (Edge, Edge);
      pub fn share(&self) -> f32;
  }
  impl App {
      /// Which view this frame draws, and whether its picture is copied at the end.
      pub(in crate::app) fn stage_frame(&mut self, ctx: &egui::Context) -> (Live, bool);
  }
  impl flood_gl::Painter {
      pub fn still_needs_page(&self);
      /// Draws the copy between the two edges, or everywhere else.
      pub fn opening(&self, painter: &egui::Painter, left: Edge, right: Edge, is_between: bool);
  }
  ```
  `opening` is one draw over the window with a third small program made from `EDGES`
  (src/flood_gl.rs:575–602): the two edges are the two rows of the edge texture, and a pixel's share
  is the product of "right of the left edge" and "left of the right edge", each smoothed over a pixel
  as the flood does. If the program does not compile, `can_keep()` is false from then on.
- Values: `now += (goal − now) · min(1, dt · 4.2)`, at rest within 0.004, `dt` from `ui::glide_time`;
  `o = smoothstep(0, 1, now)`; with `e0 = front` kept within the window and `q = wobble · (1 − o)`,
  the left edge is `e0 + q − (e0 + 90) · o` and the right one `e0 + q + (width − e0 + 90) · o`. The
  timeline's playhead is `lerp(front, its place, o)` while the detail view is live.
- Frames, as decision 1 says. Opening from rest: one more frame of the main view with `keep` of the
  whole window after `paint_flood`; then the detail view with `opening(…, false)`, the copy outside
  the edges. Closing from rest: one more frame of the detail view with `keep`; then the main view with
  `opening(…, true)`, the copy between the edges, and `e0` is the live front. A reversal
  keeps the copy and the live view and runs `now` the other way; at rest the view that belongs to the
  goal is drawn alone. `still_needs_page` holds the copy over `tidy_flood`.
- While the detail view of a theme with a flood is live, `step_flood` runs for the main view's
  background without painting, so the front and its waves go on.
- Clicks go to the live view. What the copy covers takes none: one `ui.interact` over each covered
  part (the bounding box of the edges), sensing clicks and drags.
- No movement, the view is simply there: no flood in the main view, `!can_keep()`, `Sight::Hidden`, a
  first frame after `attach`, a window whose size changed since the copy, no current song, signing
  out, the WinAMP look. Where shaders are missing but the window is seen, the pieces of the detail
  view fade in over `drawer::SECONDS` (0.24 s) on its background.
- Calm keeps the movement and has no waves (`wobble` is 0).

- [ ] **Tests:**
  - `src/app/pieces/opening.rs`: `it_opens_from_the_front_to_both_sides` (at `now` 0 both edges are at
    the front, at 1 they are beyond both ends of the window, in between left < right for every row);
    `it_is_open_after_about_a_second` (60 steps of 1/60 s give more than 0.98);
    `closing_turns_around` (a new goal at 0.5 keeps `now` and runs back);
    `the_front_stays_inside_the_window` (a front of −50 or `width + 50`);
    `it_is_as_fast_at_30_frames`.
  - App tests with `flooded.painter.hold_page()` and `set_state(Works)`:
    `one_more_frame_of_the_main_view_and_then_the_detail_view` (frame 1 after the click has the main
    view's pieces and no relief, frame 2 the relief and one more callback);
    `no_frame_draws_both_views`; `a_click_on_the_covered_part_reaches_nothing`;
    `escape_in_mid_opening_runs_it_back`;
    `without_a_copy_the_view_fades_in` (`fail_to_keep`: no curtain, pieces with rising opacity);
    `a_window_opened_again_shows_the_view_at_rest` (`detach`, `attach`: no curtain, no fade);
    `a_resize_ends_the_movement`; `a_song_change_in_mid_opening_does_not_move_the_edges`;
    `nothing_opens_in_a_hidden_window` (the next visible frame shows the detail view at rest);
    `glass_opens_as_before`.
- [ ] Run, fail, implement, run everything.
- [ ] Pixels: with `Painter::keep_pictures` (src/flood_gl.rs:72) and
  `~/.cache/scratch/format/step4/check_flow.py` as the model, one frame at `now` 0.5: left of the left
  edge the picture is the main view's, between the edges the detail view's, right of the right edge
  the main view's, each to 2 of 255 away from the edges.
- [ ] Commit: `feat(flood): open the detail view from the front`.

### Task 11: Measure, document, show

**Files:** Modify `API.md` (Elements 198–238, Large text, What a design leaves out 454–473), `README.md`,
the spec (numbers measured).

- [ ] **CPU**, release build, 500 songs open, demo with its beat, headless sway,
  `~/.cache/scratch/format/step4/cpu.sh` as the model, each state twice for 30 s: Glass's detail view
  (the reference), Flood's on Lyrics, Song and Queue, with Calm on Song, paused, without focus, hidden,
  and during ten openings and closings. Instructions per frame as in step 4. Target: every playing
  state at most 1.5 times the reference per frame; paused and hidden at most 0.5 % with two frames a
  second. If a state misses: first look at the lyrics (tessellation per frame), then at the bars.
- [ ] **Software renderer:** the same build with `LIBGL_ALWAYS_SOFTWARE=1` in the headless sway.
  Pictures of the detail view on all rungs (`OXYTIDE_RELIEF_RUNG=fine|coarse|plain`, read in debug
  builds only) match the hardware pictures by eye; the log has no shader or framebuffer warning; the
  step-down happens by itself and is logged once.
- [ ] **Integrated graphics**, at any time before the pull request and only if the Radeon is switched
  on by then (do not ask, do not wait): the headless sway and the app on its render node, the CPU list
  above for Lyrics and Queue, and the gaps between frames. Passed if `Fine` holds 60 frames.
  Otherwise note which rung it settles on. Without that card: write into the
  pull request that decision 18 was only tried on the software renderer.
- [ ] **Graphics memory:** the size of the target at 1440 × 900, 2560 × 1440 and 3840 × 2160 from the
  log, against decision 17.
- [ ] **Docs:** `API.md` gets the three elements with their rules and `playhead`, a section "The
  detail view of Flood" on the pattern of "The flood" (what the levels are, what the mouse does, what
  Calm does), the new lines of "What a design leaves out" (`tabs` and `levels`), and what the relief
  does not do. The spec gets the measured numbers under "Probe results". `README.md`: one sentence.
- [ ] **Run everything**, then `nix flake check -L`.
- [ ] **Let the user see it** (the controller's step): a test version with their songs, with the two
  lists of Part A from the table at the top.
- [ ] **Commit and open the pull request** (the controller's step): `docs: describe the detail view`,
  then the pull request "Flood's detail view: relief and timeline".

---

# Part B: the queue level

### Task 12: What the covers do

**Files:** Create `src/app/pieces/queue_level.rs`; modify `src/app/pieces/relief.rs`,
`src/app/pieces/timeline.rs`.

**Interfaces:**
- Consumes: `axis()`, `Stage`, `queue_jump`, `queue_remove`, `toggle_play` (src/app.rs:1562–1607, 1958);
  `jam_added_by`, `jam_added_now` (as `queue_panel` uses them, src/app/pieces/queue.rs); `relief::cover`
  with `on_axis`.
- Produces:
  ```rust
  impl App {
      /// The covers of the songs in view on the queue level, and what the mouse does on them.
      pub(super) fn queue_covers(&mut self, ui: &mut egui::Ui, scene: &relief::Scene) -> Vec<(relief::Cover, egui::TextureId)>;
      pub(super) fn queue_texts(&mut self, ui: &mut egui::Ui, area: egui::Rect);
  }
  ```
- Active while `far > 0.5`. Each cover in view is one `ui.interact` with the id
  `("queue cover", song id, place in the queue)`. A click on the current cover calls `toggle_play`, on
  another `queue_jump`. Pressing remembers id and place; letting go acts only if that place still
  holds that id. Pointing at a cover other than the current one shows a round button with `icons::X`
  in its top right corner, 22 points, id `…with("remove")` (as queue.rs does), which calls
  `queue_remove`. The hover text of a cover is "Title · Artist", and in a jam the name from
  `jam_added_by` in a second line. Removing needs a pointer, as in the panel today.
- `queue_texts`, in the timeline's area: "Clear" at the top right while songs are to come, which
  removes them from the last to the first as the panel does (src/app/pieces/queue.rs); "No more tracks
  in the queue." where the next song would stand when none is to come.
- The panel's list, and where each line is now:

  | Queue panel | Queue level |
  |---|---|
  | "Now playing" with the current song | The current cover with its blocks, title and artist at the top |
  | "Next up", up to 150 rows | The covers after it |
  | Click on a row | Click on a cover |
  | X on a row | X on a cover |
  | "Clear" | "Clear" |
  | "No more tracks in the queue." | The same text |
  | Who added a song (jam) | Hover text; the jam drawer still lists it |
  | The pills "Queue" and "Jam" | The jam stays in the drawer (`open_jam`, src/app/pieces/mod.rs:609) |
  | The close button | The level switch, Esc |
  | Scrolling | Dragging the covers (Task 13) |

- [ ] **Tests** in `src/app/pieces/queue_level.rs`:
  - `a_click_on_a_cover_plays_that_song`, `a_click_on_the_current_cover_pauses`.
  - `pointing_at_a_cover_shows_a_button_that_removes_it`; the current cover has none.
  - `clear_empties_what_is_to_come_and_keeps_the_song`.
  - `an_empty_queue_says_so`.
  - `a_click_never_reaches_another_song_than_the_one_pressed`: between press and release the song
    before it is removed (`queue_remove`, and in a jam an `Op::Remove` from another member): nothing
    is played, nothing removed.
  - `the_same_song_twice_in_the_queue_is_two_covers`: no id clash, each removes itself.
  - `covers_do_nothing_on_the_song_level`: a click there is the relief's play and pause.
  - `in_a_jam_the_room_is_asked`: a click sends `Op::PlayEntry`, the X sends `Op::Remove`.
  - `the_previous_song_can_be_played_and_removed`.
- [ ] Run, fail, implement, run everything.
- [ ] Commit: `feat(ui): play and remove songs on the queue level`.

### Task 13: The row of 150 songs

**Files:** Modify `src/app/pieces/queue_level.rs`, `src/app/pieces/timeline.rs`, `src/app.rs`
(`prefetch_covers`).

**Interfaces:**
- Consumes: `View::move_row`, `View::follow_song`, `want_cover_ahead` (src/app.rs:5580) and
  `COVERS_AHEAD`.
- Produces: `App::drag_row(&mut self, ui: &egui::Ui, covers: &egui::Response)`.
- A drag that begins on the covers' row, beyond `max_click_dist`, moves the row by the pointer's way
  and is no click. A horizontal wheel over the relief or the timeline moves it too. The row ends at
  the first and the last song of the axis. It holds for 4 s without pointer movement over the view and
  then glides back. When the current song changes, the song at the left end stays where it is.
  Covers are asked for only for songs in view and one window's width ahead, at 320 pixels, at most
  twelve besides the current one. Songs out of view register nothing and draw nothing.

- [ ] **Tests:**
  - `dragging_the_covers_reaches_the_150th_song`: with 200 songs, repeated drags end with the 150th
    after the current one in view and go no further.
  - `a_drag_is_not_a_click`: no song starts.
  - `a_drag_on_the_waveform_seeks_and_does_not_move_the_row`.
  - `the_row_glides_back_after_four_seconds`, and not while the pointer moves over it.
  - `the_row_stays_when_radio_appends_songs` and `…when_the_song_changes`.
  - `only_covers_in_view_are_asked_for`: with 200 songs at most 13 cover requests in a frame.
  - `a_queue_of_150_songs_costs_no_more_than_nine`: the shapes of a frame do not grow with the queue.
  - `covers_out_of_view_take_no_clicks`.
- [ ] Run, fail, implement, run everything.
- [ ] Commit: `feat(ui): drag the queue level through the queue`.

### Task 14: The queue button, and what is left out

**Files:** Modify `src/app/pieces/mod.rs` (`carry_out`, 617–644), `src/app/pieces/drawer.rs`
(`FUNCTIONS`), `src/app/pieces/more.rs` (the entry "Queue", 388), `API.md`, the spec.

**Interfaces:**
- Produces: `Stage::opens_on: Option<timeline::Wish>`, which the next `view.open` takes in place of
  `Wish::Auto`; `Stage::before_queue: Option<timeline::Wish>`, the wish the button replaced.
- `Want::Queue` in a theme whose shown `[detail]` drawing has a `timeline`: if the detail view is
  closed, open it with `Wish::Level(Level::Queue)`; if it is open on another level, remember that
  wish and go to Queue; if it is open on Queue, go back to the remembered wish, so someone who had
  picked Song gets Song again. Nothing remembered (the view was opened by the button, or Queue was
  picked on the switch) means automatic. Without a current song, and in themes without a `timeline`,
  everything is as today (`open_drawer(Drawer::Queue)` or the panel). `open_jam` is unchanged.
- `FUNCTIONS`: "a song in the queue", "a song less in the queue" and "an empty queue" get the queue
  level as their way in Flood.

- [ ] **Tests:** `the_queue_button_opens_the_queue_level_in_flood`,
  `pressed_again_it_goes_back_to_the_level_before` (Song picked, button, button: Song; automatic,
  button, button: automatic; opened by the button, button: automatic),
  `without_a_song_it_opens_the_drawer`,
  `glass_and_board_keep_their_queue_panel`, `a_theme_without_a_timeline_keeps_the_drawer`,
  `the_jam_still_opens_in_the_drawer`; `nothing_is_lost_in_flood` at all four window sizes.
- [ ] Run, fail, implement, run everything.
- [ ] CPU: the Queue level with 150 songs to come and with nine, as in Task 11. Same target.
- [ ] Docs: `API.md` ("What a design leaves out": the queue button with a `timeline`), the spec.
- [ ] Run everything, `nix flake check -L`.
- [ ] **Let the user see it** (controller), with the two lists of Part B.
- [ ] **Commit and open the pull request** (controller): `feat(flood): the queue level takes the queue's place`.

---

# Part C: whole-song waveforms

### Task 15: A stream to measure

**Files:** Modify `src/tidal.rs` (beside `stream_info_at`, 1261–1313), `src/net.rs` (`Cmd`, `Ev`,
`read_only`), `src/demo.rs` (beside `Cmd::ResolveTrack`, 429).

**Interfaces:**
- Produces: `Tidal::envelope_info(&self, track_id: u64) -> Result<StreamInfo>`, which is
  `stream_info_at(track_id, "LOW")` and nothing after it; `Cmd::ResolveEnvelope { track_id: u64 }`;
  `Ev::EnvelopeStream { track_id: u64, info: StreamInfo }` and
  `Ev::EnvelopeFailed { track_id: u64, is_refused: bool }`; `tidal::Refused(pub u16)` and
  `tidal::refusal(error: &anyhow::Error) -> Option<u16>`, on the pattern of `SessionExpired`
  (src/tidal.rs:107–114).
  The command is a read command with its own client copy, does not read or write `Prepared`, does not
  call `audio::warm`, and turns every error into `EnvelopeFailed` without a toast, a sign-out or
  `Ev::Offline`. The demo answers with `OXYTIDE_DEMO_WAVEFORM_STREAM` if it is set, so that a test
  server can tell the two kinds of request apart and slow one of them, else with the test stream of
  `OXYTIDE_DEMO_STREAM`, and with nothing if neither is set.
- `get_value` attaches `Refused` to its error for a 429 and a 403 (src/tidal.rs:362); the message
  stays as it is. `is_refused` is true for those. A 401 with a playback sub status
  (src/tidal.rs:348–352) is about the one song and is not a refusal.

- [ ] **Tests:** `src/tidal.rs`, against its test server: `a_waveform_asks_for_low_and_nothing_better`
  (one request with `audioquality=LOW`; on a 404 no second request);
  `an_encrypted_low_stream_is_a_failure`; `a_429_and_a_403_are_refusals` (`refusal` gives the status,
  for a 404, a 500 and a 401 with a sub status it gives `None`, and other callers see the same
  message as before). `src/net.rs`: `a_waveform_request_leaves_prepared_alone`,
  `its_failure_is_silent` (no `Ev::Offline`, no `Ev::SessionExpired`, no toast).
- [ ] Run, fail, implement, run everything.
- [ ] Commit: `feat(net): resolve a stream for a waveform`.

### Task 16: The loader

**Files:** Modify `src/envelope.rs`, `src/audio/decode.rs` (make opening a `Source` usable from
outside: what `Job::run` does at 225–300 for `File`, `Segments` and `Local`), `src/audio/stream.rs`,
`src/audio/mod.rs` (re-export, `AudioEv`, the engine's tick near 729).

**Interfaces:**
- Consumes: `manifest::Source`, `StreamReader`, `download::crypto::Reader` (as decode.rs opens them),
  `Meter`.
- Produces:
  ```rust
  // src/audio/decode.rs
  /// Calls `each` with the decoded rate and the interleaved stereo of every packet of `source`, from its start.
  pub fn read_all(source: &Source, codec: Option<&str>, stop: &AtomicBool, each: &mut dyn FnMut(u32, &[f32])) -> Result<()>;

  // src/audio/stream.rs
  pub const FED: u64 = (AHEAD * 3 / 4) as u64;
  pub const HUNGRY: u64 = (AHEAD / 2) as u64;
  #[derive(Clone)]
  pub struct Supply(/* the reader's shared state, as `Stopper` holds it */);
  impl StreamReader { pub fn supply(&self) -> Supply; }
  impl Supply {
      /// The bytes that wait beyond the reader, and whether the end of the stream has arrived.
      pub fn ahead(&self) -> (u64, bool);
  }

  // src/audio/mod.rs
  AudioEv::Fed(bool)
  /// `decks`: what each deck's stream has ahead; `None` while it is not open. Saved songs are left out.
  fn fed(was: bool, decks: &[Option<(u64, bool)>]) -> bool;

  // src/envelope.rs
  pub const LONGEST: f64 = 20.0 * 60.0;
  pub const WORK_SHARE: f32 = 0.25;
  #[derive(Default)]
  pub struct Collector { /* a meter and the values so far */ }
  impl Collector {
      pub fn push(&mut self, rate: u32, stereo: &[f32]);
      /// `None` if fewer than 90 % of the promised seconds came.
      pub fn finish(self, promised: f64) -> Option<Envelope>;
  }
  pub enum Loaded { Done { song: u64, envelope: Envelope }, Failed { song: u64 } }
  pub struct Loader { /* the thread, its stop flag, the song, the results */ }
  impl Loader {
      /// Stops what it was loading.
      pub fn load(&mut self, song: u64, source: Source, codec: Option<String>);
      pub fn stop(&mut self);
      pub fn song(&self) -> Option<u64>;
      pub fn take(&mut self) -> Option<Loaded>;
  }
  ```
- One thread at a time, named `oxytide-envelope`. After each second of audio it has decoded, it sleeps
  `(1 − WORK_SHARE) / WORK_SHARE` times as long as that took, and checks `stop` before and after. A
  result wakes the interface with `crate::wake::wake()`. A stream that gives fewer than 90 % of the
  seconds the track promised is a failure. `Drop` stops the thread. The playing song's `Job::run`
  uses the same opening code and behaves as before.
- Rates: `read_all` hands on `decoded.spec().rate` of each packet, never `params.sample_rate`, and
  the `Collector` measures through Task 3's `measure`. See Task 3 for why.
- Playback first (decision 25): the decode job puts its reader's `Supply` into `Status` before the
  reader goes to symphonia. On each tick the engine calls `fed` over the playing and the preloaded
  deck and sends `AudioEv::Fed` when the answer changes; it is a quiet event. `fed` is true without
  decks; false if a deck is not open or, without its end, has fewer than `HUNGRY` bytes ahead; true
  again once every deck has its end or `FED` bytes; in between it keeps its answer. `stop` on the
  loader also closes its connection (the reader's `Stopper`, src/audio/stream.rs:218), because the
  reader fetches a whole `LOW` file at once whatever the decoder's pace. Check that a stream of
  segments keeps the same window as a single file, and say so if it does not.

- [ ] **Tests** in `src/envelope.rs` with `audio::test_wav` and `audio::test_server`:
  - `a_whole_song_is_loaded`: three seconds give 300 values of the tone and `is_whole()`.
  - `it_matches_what_the_decoder_measures_while_playing`: the same file through Task 3's way gives the
    same values ± 1.
  - `a_stop_ends_it_soon`: a server that serves slowly; `stop` returns within 0.5 s and no result
    comes.
  - `a_new_song_replaces_the_one_loading`.
  - `a_stream_that_breaks_off_is_a_failure`, `a_file_that_is_no_audio_is_a_failure`.
  - `it_rests_three_quarters_of_the_time`: the thread's CPU time over a long file is at most 40 % of
    the wall time.
  - `a_saved_song_is_read_from_disk`: a `Source::Local` made as the download tests make one.
  - `the_collector_goes_by_the_rate_of_the_packets`: ten seconds of packets at 22,050 Hz for a song of
    ten seconds give a whole envelope of 1,000 values; the same packets counted at 44,100 Hz would be
    five seconds, which `finish` refuses.
  - `a_stopped_loader_closes_its_connection`: the test server sees the request end within a second.
  - `src/audio/stream.rs`, `a_stream_tells_how_far_it_is_ahead`: a file of 6 MiB that nobody reads
    reaches `FED` and is not at its end; one of 1 MiB says 1 MiB and "end"; after reading 3 MiB of a
    server that then serves nothing more, less than `HUNGRY` is left.
  - `src/audio/mod.rs`, `playback_is_fed_or_it_is_not`: no decks: true; `(2.5 MiB, false)` keeps the
    answer it had; `(1 MiB, false)`: false; `(3 MiB, false)` and `(100 KB, true)`: true; one hungry
    deck of two: false; a deck that is not open: false.
  - `src/audio/decode.rs`: the existing decode tests pass unchanged.
- [ ] Run, fail, implement, run everything.
- [ ] Commit: `feat(envelope): load the loudness of a whole song`.

### Task 17: When a waveform is loaded

**Files:** Modify `src/app.rs` (`tick` at 2892, the events, `detach`), `src/app/pieces/stage.rs`,
`src/config.rs`, `src/app/settings_view.rs` (`appearance_page`, 507), `src/demo.rs` (`settings`).

**Interfaces:**
- Consumes: Tasks 15 and 16; `Downloads::local` (src/download/mod.rs:481); `peek_next`
  (as `prefetch_covers` uses it, src/app.rs:2369); `Sight`.
- Produces: `Settings::whole_waveform: bool`, on by default and off in the demo's settings;
  `envelope::AHEAD: usize = 1`; `envelope::GIVE_WAY: u8 = 3`;
  `envelope::REFUSED: Duration = 15 min`; `App::fed: bool`, true at the start and set by
  `AudioEv::Fed`; `App::load_waveforms(&mut self)`, called from `tick`.
- `load_waveforms` picks at most one song and only if all of this holds: the setting is on; the detail
  view of a design with a `timeline` is shown and the window is not `Sight::Hidden`; the loader is
  idle; the current song started at least 2 s ago and is not loading; playback is fed; no refusal
  holds. The order: the current song,
  then the next `AHEAD` in play order, then saved songs in view on the queue level, nearest first.
  A song is skipped if its envelope is whole, it failed in this run, it has no length or is longer
  than `LONGEST`, or (unless it is saved) the app is offline. A saved song goes straight to the loader
  with `Downloads::local`; another one sends `Cmd::ResolveEnvelope`, and `Ev::EnvelopeStream` starts
  the loader if the song is still wanted. The loader is stopped when the window hides, the detail view
  closes, the setting goes off, the user signs out, or the song being loaded is no longer one of the
  wanted ones (a skip). `Loaded::Done` goes to `envelopes.set_whole`. In a jam everything is the same
  and nothing is sent to the room.
- Playback first: when `fed` turns false, the loader is stopped in the same tick, also for a saved
  song, and an answer to `Cmd::ResolveEnvelope` that arrives meanwhile is dropped. The song stays
  wanted and is picked again once playback is fed. After `GIVE_WAY` such stops a song is left alone
  for this run.
- Refusals: `Ev::EnvelopeFailed` with `is_refused` stops all requests for `REFUSED`; the second one in
  a run stops them for the run. Saved songs are still read. One line in the log each time, no toast.
- The setting, in *Appearance* after *Motion*: "Waveform of the whole song", with the hint "Loads a
  small version of the current and the next song (about 3 MB each) to draw them ahead. Only in designs
  with a timeline."

- [ ] **Tests** in `src/app/pieces/stage.rs`:
  - `nothing_is_asked_for_in_the_first_two_seconds`, then one `Cmd::ResolveEnvelope` for the current
    song.
  - `skipping_through_songs_asks_for_nothing`: five songs skipped a second apart.
  - `the_next_song_follows_the_current_one_and_no_third`.
  - `nothing_is_loaded_for_a_hidden_window`: `Sight::Hidden` at any moment stops the loader and sends
    nothing; the next visible frame goes on.
  - `nothing_is_loaded_with_the_view_closed`, `…in_glass`, `…with_the_setting_off`, `…offline`,
    `…in_the_demo`.
  - `a_saved_song_needs_no_request` (also offline).
  - `a_song_that_failed_is_not_asked_for_again`.
  - `the_loader_waits_until_the_playing_stream_is_ahead`: `AudioEv::Fed(false)` in the first second;
    nothing is sent after 5 s; `Fed(true)` brings one request.
  - `a_playing_stream_that_stalls_stops_the_load`: while the current song's waveform loads,
    `Fed(false)`: after the next frame `loader.song()` is `None`, nothing new is sent, and a stream
    answer that arrives now starts nothing.
  - `the_load_goes_on_when_the_stream_is_ahead_again`, and
    `after_three_stops_a_song_is_left_alone`.
  - `fetching_the_next_song_ahead_holds_the_loader_too`: `Fed(false)` while the engine preloads.
  - `a_refusal_stops_all_requests_for_a_quarter_of_an_hour`: `EnvelopeFailed { is_refused: true }`
    for one song; song changes send nothing for 15 minutes, then one request; a saved song is still
    read. `a_second_refusal_stops_them_for_the_run`.
  - `a_long_mix_and_a_song_without_a_length_are_not_loaded`.
  - `a_song_that_is_known_is_not_loaded_twice`.
  - `a_stream_that_arrives_for_a_skipped_song_is_dropped`.
  - `closing_to_the_tray_stops_the_load_and_keeps_what_is_known`.
  - `the_waveform_ahead_is_drawn_once_it_is_there`: after `Loaded::Done` the bars right of the
    playhead are known.
- [ ] Run, fail, implement, run everything.
- [ ] Commit: `feat(envelope): load waveforms while the detail view is open`.

### Task 18: Measure, document, show

- [ ] **Traffic and requests**, against a local server that counts
  (`OXYTIDE_DEMO=1 OXYTIDE_DEMO_STREAM=…` with the setting on): ten songs played for 20 s each give at
  most 20 stream requests for waveforms and the bytes of 20 files; skipping through 20 songs a second
  apart gives none; a hidden window gives none.
- [ ] **Playback first**, with the server serving the playing file at 100 KB/s: no waveform file is
  asked for while the song plays, and the log has no "the stream stalled". Then the line is opened in
  mid-song: the waveform arrives. Then it is closed while a waveform loads: that request ends.
- [ ] **CPU:** the loader's thread at most 30 % of one core while it works, and a song of four minutes
  ready within 15 s; the detail view's own numbers as in Task 11, while a waveform loads.
- [ ] **Memory:** the store after 250 songs holds 200 and at most 8 MiB.
- [ ] **Docs:** `API.md` (one paragraph in the section on Flood's detail view), `README.md` (the
  setting), the spec (what was measured).
- [ ] Run everything, `nix flake check -L`.
- [ ] **Let the user see it** (controller), with the two lists of Part C. This is the first run against
  TIDAL: watch the log for refused requests and say what it showed.
- [ ] **Commit and open the pull request** (controller): `feat(flood): waveforms of whole songs`.

---

## Not checked while planning

- Whether TIDAL counts a `playbackinfopostpaywall` request for `LOW` as anything on its side. The app
  reports no plays itself (there is no such call in `src/`), and it already sends such a request when
  the pointer rests on a song (`Cmd::Prepare`). TIDAL was not contacted.
- The time the loader needs for a real `LOW` stream. symphonia reads the AAC-LC core of such a stream
  (`symphonia-codec-aac` 0.5.5, `aac/mod.rs:101`), and the app plays `LOW` today
  (src/config.rs:203–205), but no stream was decoded for this plan. Task 18 measures.
- Whether a `LOW` stream decodes at another rate than its container names. Tasks 3 and 16 measure by
  the packet's rate either way. Playback goes by the container's rate (src/audio/decode.rs:276, 317),
  so if the two differ, a song played in `LOW` would run at the wrong speed today. That would be an
  older fault and is not part of this plan.
- Whether a stream of segments keeps the same 4 MiB window as a single file (decision 25 assumes it;
  Task 16 checks), and whether 3 MiB ahead is reached within the first seconds on the user's line.
- Integrated graphics, OpenGL ES, Windows and macOS.
- The exact syntax of Flood's `[detail]` in Task 9 against the reader; the values are meant, the
  spelling is the reader's.
