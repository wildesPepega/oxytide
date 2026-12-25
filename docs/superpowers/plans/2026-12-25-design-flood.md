# Flood Main View Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Flood can be picked in *Settings → Appearance*: a main view in two colours of the song, with a front that moves with the music and stands at the playing position, and a wall of covers for the library.

**Architecture:** `src/theme/flood.toml` goes through the same reader as every other design. The interface is drawn once in the colours of the ground. A paint callback at the end of the main view copies the framebuffer and draws the flooded area with the two colours swapped, leaving out the covers. `src/flood.rs` works out where the front is without egui's `Ui` or OpenGL, `src/flood_gl.rs` only draws.

**Tech Stack:** Rust, egui/eframe 0.31 with glow (OpenGL 3.3 or ES 3.0), `wayland-client` (already a dependency), the fonts Unbounded and Onest.

**Spec:** `docs/superpowers/specs/2026-12-23-design-themes-design.md`, step 4 of "Order of work". Read "Main view: Flood", "The wall of covers", "Motion and CPU", "How to build it", "Numbers from the mockup" and "Probe results" before the first task.

## Two pull requests

- **Part A, Tasks 1 to 7:** Flood without the wall. "Playlists" opens the library in the drawer, which exists already.
- **Part B, Tasks 8 to 10:** the wall of covers. It replaces the library in the drawer.

Part A is usable on its own, and the moving edge of the wall builds on the shader that Part A brings.

## Global Constraints

- Glass stays the default until step 6. Glass, Board and all colour themes look as before, except for the points listed under "What changes outside Flood".
- A function that exists today can be reached in Flood.
- Smallest window: 960 × 600 points at 100 %, 480 × 300 at 200 %.
- In a view with the flood, everything except covers is `dark`, `light` or a mix of the two.
- Frames per second in the main view while music plays: at most 30, without focus 15. Mouse movement draws at most 60. Paused and settled: 2. Window not visible: 2, and no animation.
- CPU per frame in Flood's main view: at most that of Glass's main view, measured with 500 songs in a release build.
- Textures, buffers, shaders and the state "shaders failed" belong to one window. `App::detach` drops them.
- Covers keep their colours. A cover that has not loaded gets no hole in the flood.
- No new crates. The only new files in the binary are four font files with their licences.
- `cargo test --workspace --locked`, `cargo check --package oxytide --no-default-features --locked` and `cargo clippy --workspace --all-targets --locked -- -D warnings` pass at the end of every task. `nix flake check -L` runs in Tasks 7 and 10.
- Commands run in the devshell: `nix --extra-experimental-features 'nix-command flakes' develop <repo> -c <command>`, without a `cd` before it.
- Never start, stop or measure the installed Oxytide. Test instances use `OXYTIDE_DEMO=1` and their own `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME` and `XDG_RUNTIME_DIR` (mode 0700), with an absolute `WAYLAND_DISPLAY`. Stop them by the PID that was started.
- Conventional Commits, no co-author or generated-by lines. Comments only where the code cannot say it.
- Every command gets a timeout. Large files go to `~/.cache/scratch/`, not `/tmp`.
- Branches: `feat/flood` from `main` for Part A, `feat/cover-wall` on top for Part B.

## Decisions the spec left open

1. **`[detail]` in `flood.toml`.** The detail view of the spec comes in step 5. Until then the section is missing, so Flood opens the arrangement of Glass in the song's two colours, without the flood.
2. **The flood lies in the layer of the main view,** as its last shape. Menus, dialogs, toasts and the drawer are in higher layers and stay untouched.
3. **Colours that are neither `dark` nor `light`,** such as `mid` or `#ff0000` in someone's own flood theme, are moved onto the line between the two before they are drawn. Otherwise they would change into something else under the flood. `danger`, `warn` and `ok` become `light` there. Popups keep the real colours.
4. **Three additions to the format.** `controls` gets `style = "round"` (today's) or `"plain"` (icons of 21 points in fields of 42, no circle). `size` on `content` sets the size of the page's name, 25 if left out. `effects = true` on a cover does nothing in a view with the flood and gives a warning. Task 7 adds all three to the spec.
5. **`rows = "covers"` gets the approved rows:** title at 16.5 points, the artist beside it at 14.5, the playing song in the strong font. Board uses these rows too and changes with them. It came out one pull request ago, so nobody has built on the old rows.
6. **Colours that arrive late.** The old flood runs out when the song starts. If the new cover is not there yet, the ground keeps its colours and glides to the new ones in 0.3 seconds when it arrives.
7. **Edges as a texture.** OpenGL ES 3.0 only promises 224 uniform vectors in a fragment shader, and an array of floats takes one per value. One edge of 129 fits, two do not. Both edges go into a small `R32F` texture that is read with `texelFetch`.
8. **The menu of a playlist** gets Shuffle, Add to queue and Download everywhere, also in Glass. Two different menus for the same playlist would be odd.
9. **The wall's place in someone's own design:** the page's area, grown in all four directions until it meets `nav`, the group around `controls`, or the edge of the window.

## What changes outside Flood

- Task 1: all timed redraws come as often as the code asks for. Today egui draws them 1/60 second early, so lists with moving bars run at 60 frames per second instead of 30, and the full-screen player without timed lyrics at up to 144 instead of 60. With timed lyrics it asks for the next frame at once while music plays, so nothing changes there. The spec asks for this under "Motion and CPU".
- Task 4: the song rows of Board (decision 5).
- Task 10: three more entries in the menu of a playlist (decision 8).

## Review Focus

1. The song changes while the last one is still running out, or several times within a second: the front starts from where it is, never jumps, and ends at the last song (Task 5, `skipping_through_songs_never_makes_the_front_jump`).
2. A cover is half scrolled out of the list, has round corners, or has not loaded: the hole is exactly what can be seen of the cover (Task 5, `a_hole_is_what_can_be_seen_of_a_cover`; Task 6, `a_cover_that_is_not_there_has_no_hole`).
3. The window closes to the tray and opens again, or the graphics card cannot do the shaders: the flood is made anew, or the view is Glass and the picker says why (Task 6, `a_new_window_tries_the_shaders_again` and `without_shaders_flood_is_glass`).
4. The song has no known length, is in a jam, or has ended: the front stands at a finite place and nothing divides by zero (Task 5, `a_song_without_a_length_has_no_flood`).
5. The mouse runs over many tiles of the wall within a second: the big title does not fill the font texture with a new size for each name (Task 10, `running_over_the_wall_draws_few_sizes`).

## Files

| File | Job |
|------|-----|
| `src/theme/flood.toml` | The design |
| `src/theme/shipped_fonts.rs` | The four font files and which weight gets which |
| `assets/fonts/` | `Unbounded-Bold.ttf`, `Onest-Regular.ttf`, `Onest-SemiBold.ttf`, `Onest-Bold.ttf`, one `OFL.txt` per family |
| `src/pulse.rs` | Bass and eight bands from the spectrum, with the last 0.8 seconds |
| `src/flood.rs` | Place and shape of the front, holes, the mesh, the change of songs |
| `src/flood_gl.rs` | Copying the framebuffer, swapping the colours, the curtain for the wall |
| `src/app/sight.rs` | Whether the window can be seen, and how often to draw |
| `src/app/pieces/text_nav.rs` | `nav` with `style = "text"` |
| `src/app/pieces/wall.rs` | The wall of covers |

---

# Part A: Flood

### Task 1: Draw as often as asked, and not at all when nobody looks

**Files:** Create `src/app/sight.rs`. Modify `src/activation.rs`, `src/ui.rs`, `src/app.rs` (`draw`, `attach`, `detach`) and every file with `request_repaint_after`.

**Interfaces:**
- Produces: `ui::repaint_in(ctx: &egui::Context, after: Duration)`; `sight::Sight { Full, Unfocused, Unknown, Hidden }`; `App::sight(&self) -> Sight`, worked out once at the start of `draw`; `sight::pace(sight: Sight, is_detail: bool, moves: bool) -> Duration`; `activation::FrameWatch`.
- The probe's code for the frame callbacks is in the local worktree `~/.cache/scratch/oxytide-probe`, `src/activation.rs`. It worked on Hyprland, but does not wake the app.

- [ ] **Step 1: Write the failing tests** in `src/ui.rs`, `src/app/sight.rs` and `src/activation.rs`

```rust
#[test]
fn a_redraw_comes_when_it_was_asked_for() {
    // egui 0.31 takes one predicted frame off the delay
    assert_eq!(delay_after(|ctx| repaint_in(ctx, Duration::from_millis(33))), Duration::from_millis(33));
}

#[test]
fn a_view_is_drawn_as_often_as_it_can_be_seen() {
    let ms = |sight, is_detail, moves| pace(sight, is_detail, moves).as_millis();
    assert_eq!((ms(Sight::Full, false, true), ms(Sight::Full, true, true)), (33, 16));
    assert_eq!((ms(Sight::Unfocused, false, true), ms(Sight::Unfocused, true, true)), (66, 33));
    assert_eq!(ms(Sight::Unknown, true, true), 150);
    assert_eq!((ms(Sight::Hidden, true, true), ms(Sight::Full, true, false)), (500, 500));
}

#[test]
fn a_second_without_an_answer_is_hidden() { /* as in the probe, for `Pending` */ }
```

`delay_after` sets `Context::set_request_repaint_callback` and gives the delay that egui passes on. Allow 1 ms for rounding.

- [ ] **Step 2: Run them.** `cargo test a_redraw_comes a_view_is_drawn a_second_without`. Expected: does not compile, `repaint_in` and `pace` are missing.
- [ ] **Step 3: Implement `repaint_in` and replace every `request_repaint_after` in `src/`.** `grep -rn 'request_repaint_after' src` then finds only `ui.rs`.
- [ ] **Step 4: Implement `FrameWatch`.** `unsafe fn new(surface: Surface, wake: impl Fn() + Send + 'static) -> Result<Self, String>`, `fn before_present(&mut self, now: Instant)`, `fn is_hidden(&mut self, now: Instant) -> bool`. Hidden means that a callback has been missing for more than a second. While it is hidden, a thread waits for the answer on the connection and calls `wake` once. `Drop` stops and joins that thread before the window goes, so it must not wait without a way to be stopped.
- [ ] **Step 5: Implement `App::sight`.** `Hidden` if the window is minimised, `window_hidden` is set or the watch says so. `Unfocused` if the watch answers and the window has no focus. `Unknown` if there is no watch and the window has no focus. `attach` makes the watch, `detach` drops it before it takes the surface.
- [ ] **Step 6: Run all tests and clippy.** Expected: pass.
- [ ] **Step 7: Check it live** on a hidden Hyprland workspace with `OXYTIDE_DEMO=1` and a log line for each change of `Sight`. Expected: `Hidden` 1 to 1.5 seconds after switching away, and `Full` or `Unfocused` within 50 ms after switching back. Then close the window to the tray while it is hidden and open it again, five times. Expected: no crash, no error from Wayland in the log.
- [ ] **Step 8: Commit.** `fix(app): draw as often as asked, and rarely while the window is hidden`

### Task 2: Bass and bands that a front can follow

**Files:** Create `src/pulse.rs`. Modify `src/eq.rs` (`Analyzer::push`, `analyse`), `src/app.rs`, `src/demo.rs`.

**Interfaces:**
- Produces: `pulse::BANDS: usize = 8`; `Pulse::default()`; `Pulse::push(&mut self, now: f64, spectrum: &[f32; SPEC_BINS])`; `Pulse::kick(&self, ago: f32) -> f32` and `Pulse::band(&self, band: usize, ago: f32) -> f32`, both from 0 to 1 for `ago` from 0 to 0.8 seconds; `App::pulse: Pulse`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn twice_as_many_runs_look_the_same_to_the_meters() {
    // a 440 Hz tone for 0.5 s, then silence; compared with the values of the old analyser every 2048 samples
    assert!(largest_difference_in_db() < 1.5);
}

#[test]
fn silence_is_zero_and_nothing_leaves_its_range() { /* all bins -100 → kick and bands 0; all bins +6 → at most 1 */ }

#[test]
fn a_beat_can_be_looked_up_later() {
    // bass at 1.00 s only
    assert!(pulse.kick(0.0) < 0.1 && pulse.kick(0.35) > 0.8);
}

#[test]
fn values_glide_between_two_runs() { /* no step between two frames 1/60 s apart is larger than 0.35 */ }

#[test]
fn quiet_music_moves_too() { /* the same beat 20 dB lower gives a kick within 0.1 of the loud one after 5 s */ }
```

For the first test, keep the values of the old analyser as constants, written down before the change.

- [ ] **Step 2: Run them.** `cargo test twice_as_many silence_is_zero a_beat_can values_glide quiet_music`. Expected: `pulse` does not exist.
- [ ] **Step 3: Change the analyser.** It runs every 1024 samples. The smoothing factors become `1 - (1 - 0.6)^(1/2)` for rising and `1 - (1 - 0.18)^(1/2)` for falling values, so that two runs do what one did.
- [ ] **Step 4: Implement `Pulse`.** `kick` is the bins from 40 to 120 Hz, the bands share 40 Hz to 16 kHz evenly by octaves. Both are relative to a reference that follows the loudest value, as in `viz_bars`. Keep 0.8 seconds, because step 5 needs 0.77 for the rings of the relief.
- [ ] **Step 5: Give the demo a beat.** Without a real stream, the demo pushes the made-up beat of the probe (`Beat` in the probe's `src/probe.rs`, 112 beats per minute), so pictures always show the same front at the same place of a song.
- [ ] **Step 6: Run all tests and clippy.** Expected: pass. Open the equaliser page and the WinAMP look with a real song and compare them with the installed version by eye.
- [ ] **Step 7: Commit.** `feat(audio): measure bass and bands often enough for moving shapes`

### Task 3: The new words and the fonts

**Files:** Create `src/theme/shipped_fonts.rs`, `assets/fonts/*`. Modify `src/theme/{read,reader,parts,fonts,color,mod}.rs`.

**Interfaces:**
- Produces: `Background::Flood`; `Design::motion: f32` (1.0 if left out); `parts::NavStyle::Text`; `parts::NavPart { Home, Search, Playlists, Settings, Library }`; `Options::Nav { style: NavStyle, show: Vec<NavPart> }`; `parts::ControlsStyle { Round, Plain }`; `Options::Controls { buttons: Vec<Button>, style: ControlsStyle }`; `Options::Time { follows_flood: bool }`; `Family::Shipped(&'static str)`; `Duo::on_axis(self, color: Color32) -> Color32`; `color::readable_on_both(text: Color32, duo: Duo) -> Color32`; `Look::in_flood(self) -> Self`.

- [ ] **Step 1: Write the failing tests** in `src/theme/read.rs`

```rust
#[test]
fn a_design_can_be_flooded() {
    let design = accepted(FLOODED); // [main] background = "flood", recipe = "duo", [motion] amount = 0.5
    assert_eq!((design.main.background, design.motion), (Background::Flood, 0.5));
}

#[test]
fn the_flood_has_its_place() {
    assert_eq!(refused(IN_DETAIL), "line 9: \"flood\" is only for [main]");
    assert_eq!(refused(IN_GLASS), "line 9: \"flood\" needs recipe = \"duo\" in [colors]");
    assert_eq!(refused(AS_COLOR), "line 9: \"flood\" is only a background of [main]");
}

#[test]
fn a_text_nav_without_settings_needs_the_settings_elsewhere() {
    // show = ["home", "library"] and no `settings` in the drawing
    assert!(refused(NO_WAY_OUT).contains("settings"));
}

#[test]
fn follow_only_works_for_the_time_over_a_flood() { /* a warning each for `cover` and for a [main] without flood */ }

#[test]
fn the_nearest_weight_is_taken() {
    // Onest: 400, 600, 700; Unbounded: 700
    assert_eq!(shipped("Onest", 500), "Onest-Regular");
    assert_eq!(shipped("Onest", 650), "Onest-SemiBold");
    assert_eq!(shipped("Unbounded", 300), "Unbounded-Bold");
}

#[test]
fn the_shipped_fonts_pass_the_check_for_theme_fonts() { /* `font_file` accepts all four without leaving out a letter */ }
```

and in `src/theme/color.rs`

```rust
#[test]
fn text_can_be_read_on_both_sides_of_the_front() {
    // for 500 random duos and opacities from 20 to 100 %: contrast on `dark`, and of the swapped colour on `light`, at least 4.5
}

#[test]
fn every_colour_of_a_flooded_look_lies_between_the_two() {
    // for 500 random duos and roles: every field of `Look::in_flood`, blended over `dark`, is within 2 of 255 of the line
}
```

- [ ] **Step 2: Run them.** Expected: does not compile, or `needs a newer version of Oxytide`.
- [ ] **Step 3: Get the fonts.** `w3f/unbounded` has `TTF/Unbounded-Bold.ttf` (396 KB). Of Onest, `google/fonts` only has the variable `ofl/onest/Onest[wght].ttf` (193 KB), so make the three static files from it with `fonttools varLib.instancer`. Neither licence reserves the font's name, so changed files may keep it. Commit the licence texts next to the files. Write the sizes into the commit message.
- [ ] **Step 4: Implement the reader and the colours.** `relief`, `timeline`, `levels` and `playhead` still need a newer version. `weight` now chooses between the shipped files and still does nothing for the user's own.
- [ ] **Step 5: Extend the random designs** in `src/app/pieces/odd_designs.rs` by the new words, and the tests for cut-off and random bytes by a flooded file.
- [ ] **Step 6: Run all tests and clippy.** Expected: pass. `glass.toml` and `board.toml` are still accepted without a warning.
- [ ] **Step 7: Commit.** `feat(theme): read the words and fonts that Flood needs`

### Task 4: Flood as a design, still without the flood

**Files:** Create `src/theme/flood.toml`, `src/app/pieces/text_nav.rs`. Modify `src/app/pieces/{mod,player,more}.rs`, `src/app.rs` (`track_row`, the pages), `src/ui.rs`, `src/theme/files.rs`.

**Interfaces:**
- Consumes: the options of Task 3.
- Produces: `files::FLOOD: &str = "builtin:flood"`, found by `find` and `choose`, not yet in the picker; `theme::read::flood() -> &'static Arc<Design>`; `App::piece_text_nav(&mut self, ui: &mut Ui, show: &[NavPart])`; `ui::plain_button(ui: &mut Ui, icon: &str, is_on: bool) -> Response`; `App::front: Option<f32>` in points, `None` without a flood, set to the playing position in this task.

**The design:** as in the spec's example, with these parts filled in. `[main.controls]` has `style = "plain"` and all eight buttons. `[main.content]` has `size = 34`, `[main.lyrics]` `style = "line"` and `size = 19`. `[[main.narrow]]` with `below = 900` has no `cover` and no `lyrics`. The one with `below = 640` also has no `nav`, but `settings` beside the page. There is no `[detail]`.

- [ ] **Step 1: Write the failing tests** in `src/app/pieces/text_nav.rs` and `mod.rs`

```rust
#[test]
fn the_text_nav_leads_everywhere() {
    // clicks on Home, Search, Playlists, Settings and the fifth playlist: the page, the field with the
    // focus, the library in the drawer, the settings menu, the open playlist
}

#[test]
fn only_five_playlists_are_listed() { /* with 12 playlists: Liked Songs and four more, in the library's order */ }

#[test]
fn flood_draws_only_its_two_colours() {
    // every page, with a queue, in 960 × 600 and 1920 × 1080: every colour of every shape outside a
    // cover lies on the line between `dark` and `light`
}

#[test]
fn nothing_is_lost_in_flood() {
    // every entry of `FUNCTIONS` in `drawer.rs`, with the way to it in Flood, in 1440 × 900, 960 × 600,
    // 700 × 500 and 480 × 300
}

#[test]
fn the_time_goes_with_the_front_and_stays_in_its_cell() {
    // position 0, 50 and 100 %: centred on the front where the cell allows it, else at the cell's edge
}

#[test]
fn a_song_row_has_title_and_artist_on_one_line() {
    // 46 points high, cover 36; a long title takes at most 60 % of the room for both
}
```

- [ ] **Step 2: Run them.** Expected: fail, `builtin:flood` is unknown.
- [ ] **Step 3: Implement the elements.** Song rows keep the heart, the mark for downloads, the length, the links to artists and the menu. Rows have neither numbers nor dividers. Where a page marks something only in red or yellow (`download_mark`, the errors of a jam, the import list), it also has an icon or a word. The dot for news lies beside "Settings".
- [ ] **Step 4: Go through all pages.** Home, search, artist, playlist, album, import, Rewind, the queue panel and the jam, with the demo and `OXYTIDE_SHOT_THEME=builtin:flood`. Covers keep their colours, everything else is text on the ground. Fix what `flood_draws_only_its_two_colours` cannot see, such as gradients that a page paints itself.
- [ ] **Step 5: Run all tests and clippy.** Expected: pass.
- [ ] **Step 6: Compare pictures.** `check.sh` for Glass: no difference. `board-run.sh`: only song rows differ. Look at both sheets, and at a sheet of Flood in ten window sizes, 1800 × 640 among them.
- [ ] **Step 7: Commit.** `feat(theme): add Flood's arrangement`

### Task 5: Where the front is

**Files:** Create `src/flood.rs`.

**Interfaces:**
- Consumes: `Pulse`, `Duo`.
- Produces:

```rust
pub const EDGE_POINTS: usize = 129;
pub type Edge = [f32; EDGE_POINTS];
pub struct Hole { pub rect: Rect, pub radius: f32 }
pub struct Now { pub song: Option<u64>, pub share: f32, pub is_dragged: bool, pub playing: bool, pub ground: Duo, pub amount: f32 }
pub struct Tide { pub front: f32, pub edge: Edge, pub flood: Duo, pub moves: bool }
pub fn displacement(y: f32, height: f32, time: f32, live: f32, pulse: &Pulse) -> f32;
pub fn mesh(edge: &Edge, screen: Rect, holes: &[Hole]) -> Vec<Pos2>;
impl Flood { pub fn step(&mut self, now: Now, dt: f32, screen: Rect, pulse: &Pulse) -> Tide; }
```

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn half_the_song_is_half_the_window() { /* share 0.5, 1440 wide, settled: front 720 ± 0.5 */ }

#[test]
fn the_front_moves_with_the_bass_and_stays_within_its_reach() {
    // at rest at most 12 · 0.82 points, on a full kick and full bands at most 116 · 0.82
}

#[test]
fn a_paused_front_is_straight_after_a_second_and_then_nothing_moves() {
    // after 1.2 s: all values of the edge equal, `moves` false
}

#[test]
fn a_new_song_lets_the_old_flood_run_out_in_its_own_colours() {
    // during 1.1 s `flood` is the old duo and the front goes left; afterwards the new duo from x = 0
}

#[test]
fn skipping_through_songs_never_makes_the_front_jump() {
    // a new song every 0.2 s for 3 s at 30 frames per second: no step above 0.3 of the width per frame
}

#[test]
fn the_same_time_gives_the_same_front_at_any_frame_rate() { /* 15, 30 and 60 per second: ends within 1 point */ }

#[test]
fn a_long_gap_between_frames_starts_no_jump() { /* 0.5 s after a pause: the first step is as large as for 1/60 s */ }

#[test]
fn a_song_without_a_length_has_no_flood() { /* share NaN, infinite and below 0: front 0, all values finite */ }

#[test]
fn a_dragged_front_follows_at_once() { /* `is_dragged`: the front is at the share in the same step */ }

#[test]
fn a_hole_is_what_can_be_seen_of_a_cover() {
    // area of the mesh = flooded area − hole, for a rectangle, radius 14, a disc, two holes that
    // overlap and a hole that lies across the front; within 0.5 %
}
```

- [ ] **Step 2: Run them.** Expected: `flood` does not exist.
- [ ] **Step 3: Implement.** The displacement has the formula and the numbers from "Numbers from the mockup", times `amount`, with seven of the eight bands over the height. The front follows a jump of the position by an exponential curve with a time constant of 0.1 seconds. A radius cuts the corners out of the hole with four fans of eight triangles. The probe's `flood_mesh` and `smooth` can be taken over.
- [ ] **Step 4: Run all tests and clippy.** Expected: pass.
- [ ] **Step 5: Commit.** `feat(ui): work out the front of the flood`

### Task 6: The colours change sides

**Files:** Create `src/flood_gl.rs`. Modify `src/cover3d.rs` (share `compile` and the two headers), `src/app.rs`, `src/app/pieces/{mod,player}.rs`, `src/app/themes_ui.rs`.

**Interfaces:**
- Consumes: `Tide`, `mesh`, `Hole`, `App::front`.
- Produces: `flood_gl::Painter::default()`; `Painter::flood(&self, painter: &egui::Painter, frame: Frame)` with `Frame { screen: Rect, edge: Edge, mesh: Vec<Pos2>, ground: Duo, flood: Duo }`; `Painter::state(&self) -> State` with `State { Untried, Works, Failed }`; `ui::note_cover(ui: &Ui, rect: Rect, radius: CornerRadius)`, called by everything that paints a cover; `App::take_holes(&mut self) -> Vec<Hole>`.

- [ ] **Step 1: Write the failing tests** in `src/app/pieces/mod.rs`

```rust
#[test]
fn the_flood_is_the_last_thing_in_the_main_view() {
    // one paint callback, after all shapes of the background layer; none in the detail view or in Glass
}

#[test]
fn a_cover_that_is_not_there_has_no_hole() { /* only the loaded ones and Liked Songs, cut by the clip rectangle */ }

#[test]
fn covers_in_menus_and_dialogs_make_no_holes() { /* open the dialog to edit a playlist: the same holes as before */ }

#[test]
fn the_colours_change_hard_with_the_song() {
    // next song with a known cover: in the first frame `look().background` is its `dark`. In Glass it glides.
}

#[test]
fn the_colours_of_the_next_song_are_known_before_it_starts() { /* `cover_colors` has its cover after one frame */ }

#[test]
fn colours_that_come_late_glide() { /* decision 6: the old ones until then, and the new ones 0.3 s after */ }

#[test]
fn a_new_window_tries_the_shaders_again() { /* state Failed, `detach`, `attach`: Untried */ }

#[test]
fn without_shaders_flood_is_glass() {
    // state Failed: Flood is drawn as Glass and the picker has the note. Another design with a flood
    // keeps its arrangement on a plain ground.
}
```

- [ ] **Step 2: Run them.** Expected: fail.
- [ ] **Step 3: Implement the painter.** Copy the framebuffer up to the furthest point of the front, then draw the mesh. For each pixel the shader works out how far it lies between `dark` and `light` of the ground, and mixes the flood's own two colours the other way round. It smooths the front over one pixel across its slope. The edge comes from the `R32F` texture (decision 7). The shader of the probe (`FLOOD_FS` in `src/probe_gl.rs`) was correct to within 2 of 255. Leave the OpenGL state as egui expects it, and log each kind of OpenGL error once.
- [ ] **Step 4: Work out the next song's colours early,** in `prefetch_covers`, for a design with the recipe `duo`. It takes the decoded cover where there is one and never decodes more than one cover per frame.
- [ ] **Step 5: List Flood in the picker,** after Glass, with its name and description. "Copy this theme" writes `flood.toml`.
- [ ] **Step 6: Run all tests and clippy.** Expected: pass.
- [ ] **Step 7: Check the pixels.** Write `check_flood.py` in the scratch folder: it takes two pictures of the same scene, without the flood and with it, and compares every pixel left of the front outside the holes with the calculated colour. Run it for all pages at 100, 125 and 150 % and in the middle of a change of songs. Expected: at most 2 of 255 off on flat areas. Put a mistake into the shader once (swap `u_dark` and `u_light`) and see the script fail.
- [ ] **Step 8: Commit.** `feat(ui): let the song flood the window`

### Task 7: Motion, frame rates, CPU and documentation

**Files:** Modify `src/config.rs`, `src/app/settings_view.rs`, `src/app.rs`, `API.md`, `README.md`, the spec.

**Interfaces:**
- Consumes: `pace`, `Flood::step`.
- Produces: `config::Motion { Full, Calm }`, `Settings::motion`, `Full` if missing in the file.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn calm_is_a_straight_front_that_still_moves_on() { /* all values of the edge equal, the front at the position */ }

#[test]
fn a_settled_flood_asks_for_two_frames_a_second() { /* paused, after 2 s: the next redraw in 500 ms */ }

#[test]
fn a_hidden_flood_does_not_move() { /* `Sight::Hidden` while playing: no step, next redraw in 500 ms */ }

#[test]
fn moving_the_mouse_draws_at_most_sixty_times() { /* 144 pointer events in a second: at most 61 frames with a step */ }
```

- [ ] **Step 2: Run them, implement, run them again.** The setting *Motion* stands in *Settings → Appearance* for every theme and applies to the flood only in this step. `[motion] amount` scales what `Full` shows.
- [ ] **Step 3: Measure the CPU** with `cpu/count.sh`, extended by `flood-main`: 500 songs, release build, three runs, instructions per frame against Glass's main view of the same build. Also count the frames while playing, without focus, paused, and on a hidden workspace. Expected: per frame at most Glass's, and 30, 15, 2 and 2 frames per second.
- [ ] **Step 4: Only if it needs more than Glass:** lay the interface out 7 times a second and draw the flood over a kept picture of it in between, as the spec describes. The pointer, the keyboard and a changed interface always give a new layout. Measure again.
- [ ] **Step 5: Try it without the fast graphics card,** with `LIBGL_ALWAYS_SOFTWARE=1`. Expected: the picture is right. The development machine has no integrated card, so write into the pull request that none was measured.
- [ ] **Step 6: Documentation.** `API.md`: `flood`, `follow`, `[motion]`, the new keys of `nav`, `controls` and `content`, the shipped fonts with `weight`, and the shorter list of words for a newer version. README: Flood in the paragraph on themes, the fonts in the credits. Spec: the three additions of decision 4.
- [ ] **Step 7: Let the user see it.** A release build with a private copy of the settings, real songs. The strength of the movement and the reference of `Pulse` are settled here, by ear and eye. Delete the copy afterwards.
- [ ] **Step 8: Run everything.** All tests, clippy, the build without default features, `check.sh`, `clicks.sh`, `board-run.sh`, `nix flake check -L`. Expected: pass. Glass differs only on the settings page.
- [ ] **Step 9: Commit and open the pull request.** `feat(ui): settle Flood's motion and describe it`. The pull request says what changes outside Flood.

---

# Part B: The wall of covers

### Task 8: The wall and its tiles

**Files:** Create `src/app/pieces/wall.rs`. Modify `src/app/pieces/{mod,text_nav}.rs`, `src/app.rs` (Esc, navigation, `profile_menu`).

**Interfaces:**
- Produces: `Wall { pub is_open: bool, pub t: f32 }` as `App::wall`; `App::open_wall(&mut self)`; `App::close_wall(&mut self)`; `wall_area(view: Rect, page: Rect, keep: &[Rect]) -> Rect`; `tiles(width: f32, window_height: f32) -> (usize, f32)` with the number per row and the side; `Want::Wall`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn the_wall_covers_page_cover_and_lyrics_but_not_nav_or_controls() {
    // Flood in 1440 × 900; Board; a design with `nav` on the right; one without `nav`
}

#[test]
fn as_many_tiles_as_fit() {
    // at least 17.5 vh wide, 18 points apart, the row filled: widths 240, 700, 1186 and 1700 at heights 300, 600 and 900
}

#[test]
fn a_tile_opens_and_its_button_plays() {
    // click on the button: plays, or pauses if it is playing, and the wall stays. Click beside it:
    // the playlist is open and the wall closed.
}

#[test]
fn everything_in_the_head_works() { /* New playlist, Import, Downloaded only (if signed in), Close */ }

#[test]
fn escape_closes_one_thing_at_a_time() { /* menu, drawer, detail view, wall, in this order */ }

#[test]
fn going_somewhere_closes_the_wall() { /* Home, Search, Ctrl + F, an artist's link, back and forward */ }

#[test]
fn the_page_below_the_wall_gets_no_clicks() { /* a click between two tiles does nothing, the wheel scrolls the wall */ }

#[test]
fn a_thousand_playlists_draw_only_what_can_be_seen() { /* covers asked for: visible rows and one more on each side */ }
```

- [ ] **Step 2: Run them.** Expected: `wall` does not exist.
- [ ] **Step 3: Implement.** The wall has an opaque ground in `background` and lies in the layer of the main view, before the flood. The order is `all_playlists()`, or `downloaded_playlists()` with the filter. The open playlist has its name in the strong font, the playing one the moving bars. An empty or still loading library says so. In this task the wall fades in and out over 0.24 seconds.
- [ ] **Step 4: Run all tests and clippy.** Expected: pass.
- [ ] **Step 5: Commit.** `feat(ui): show the library as a wall of covers`

### Task 9: The wall flows in

**Files:** Modify `src/flood.rs`, `src/flood_gl.rs`, `src/app/pieces/{mod,wall}.rs`.

**Interfaces:**
- Consumes: `Wall::t`, `wall_area`, `displacement`.
- Produces: `Painter::keep(&self, painter: &egui::Painter, area: Rect)`, which copies the page; `Painter::curtain(&self, painter: &egui::Painter, area: Rect, edge: Edge)`, which draws the copy right of the edge; `flood::Side { Everywhere, LeftOf { area: Rect, edge: Edge }, RightOf { area: Rect, edge: Edge } }` as a new field of `Frame`.

**The order of drawing** while the wall moves: page, `keep`, wall, `curtain`, then the flood twice, once with the holes of the wall and `LeftOf`, once with the holes of everything else and `RightOf`. `RightOf` includes all that lies outside the area. This way a cover that the moving edge runs through keeps its colours on both sides.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn the_wall_is_open_after_a_second() { /* t = 1 after 0.9 to 1.2 s; closing in the middle turns around without a jump */ }

#[test]
fn a_moving_wall_has_two_floods_and_a_still_one_has_one() {
    // t = 0.5: keep, curtain, LeftOf, RightOf. t = 1 and t = 0: one flood, no copy, holes of what can be seen
}

#[test]
fn without_a_flood_the_wall_fades() { /* Board, and Flood with failed shaders: no callback */ }

#[test]
fn calm_motion_has_a_straight_edge() { /* `Motion::Calm`: all values of the wall's edge equal */ }
```

- [ ] **Step 2: Run them.** Expected: fail.
- [ ] **Step 3: Implement.** The edge starts at the side of the area where `nav` is, or at the left without one. It carries the displacement of the front.
- [ ] **Step 4: Run all tests and clippy, then check the pixels** with `check_flood.py` at t = 0.3 and 0.7, with the front left of the wall's edge, right of it, and across it. Expected: covers unchanged, everything else at most 2 of 255 off.
- [ ] **Step 5: Commit.** `feat(ui): let the wall flow in like the flood`

### Task 10: Pointing, menus and the way there without `nav`

**Files:** Modify `src/app/pieces/{wall,text_nav,library,drawer,player,large_text,odd_designs}.rs`, `src/app.rs` (`PlAction`, `playlist_menu`, `apply_pl_action`, `profile_menu`), `API.md`, `README.md`.

**Interfaces:**
- Consumes: `App::wall`.
- Produces: `PlAction::{Shuffle, Queue, Download(bool)}`; `App::pending: Option<(String, PlAction)>` in place of `pending_play`; `App::pointed: Option<Pointed>` with `Pointed { title: String, note: String }`, which `title` and `artist` show instead of the song.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn pointing_at_a_tile_names_it_below() {
    // title: the playlist's name, artist: "128 songs", "1 song", or nothing if the number is not known.
    // Neither is a link then. The song comes back when the mouse leaves, and when the wall closes.
}

#[test]
fn running_over_the_wall_draws_few_sizes() {
    // 60 tiles in a second: the big title changes only where the mouse rests for 0.1 s, and the
    // font texture is emptied at most once
}

#[test]
fn a_playlist_can_be_shuffled_queued_and_downloaded_from_its_menu() {
    // with its songs in the cache, and without: then after they have loaded. Another choice in the
    // meantime takes the place of the first one. A failed download of the list says so in a toast.
}

#[test]
fn without_nav_the_settings_menu_opens_the_wall() { /* from the detail view too, which closes */ }

#[test]
fn a_collapsed_glass_library_works_as_before() { /* a click opens, a second one within 0.4 s plays */ }
```

- [ ] **Step 2: Run them.** Expected: fail.
- [ ] **Step 3: Implement.** Shuffle plays the list from a random song with shuffle on, and leaves shuffle on. Remove `Drawer::Library` and everything only it used. "Playlists" in the text nav and in the settings menu opens the wall.
- [ ] **Step 4: Extend the random designs** by an open wall, so that every accepted design can open it, close it and play from it down to 480 × 300.
- [ ] **Step 5: Documentation.** `API.md`: the row for `nav` under "What a design leaves out", and Esc. README: one picture of Flood with the wall, made with the demo's covers.
- [ ] **Step 6: Measure the CPU** with the wall open and 100 playlists. Expected: per frame at most Glass's main view.
- [ ] **Step 7: Run everything** as in Task 7, Step 8. Expected: pass. Glass differs only on the settings page and in the menus of playlists.
- [ ] **Step 8: Let the user see it,** as in Task 7, Step 7.
- [ ] **Step 9: Commit and open the pull request.** `feat(ui): reach every playlist from the wall`
