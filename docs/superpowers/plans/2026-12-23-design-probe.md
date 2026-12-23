# Flood and Relief Probe Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Find out, with throwaway code in the real app, whether the flood, the opening into the detail view and the relief work in egui, what they cost, and whether Oxytide can tell on Wayland that its window is not visible.

**Architecture:** A debug-only view (`src/probe.rs`) replaces the normal window content when `OXYTIDE_PROBE` is set. It draws a hard-coded Flood main view and a detail view with egui and two OpenGL paint callbacks (`src/probe_gl.rs`), driven by an invented beat, because the demo mode has no sound. A script compares its CPU use with today's views from the same build.

**Tech Stack:** Rust, egui/eframe 0.31 (glow), OpenGL 3.3 / ES 3.0, wayland-client 0.31, bash, Python 3 with ImageMagick for reading pixels.

**Spec:** `docs/superpowers/specs/2026-12-23-design-themes-design.md` (sections "The look", "Motion and CPU", "How to build it", "Numbers from the mockup")

## Where this stands in the whole project

This plan covers step 1 of the spec's "Order of work". The other steps get plans of their own, written once this one has a result, because it decides how the flood is drawn and how often the interface is laid out.

| Step | Pull request | Plan |
|------|--------------|------|
| 1 | none, the code is thrown away; the results go into the spec | this file |
| 2 | Roles for colours, fonts and shapes, same look | after step 1 |
| 3 | Theme format, grid, elements, Glass as a file | after step 2 |
| 4 | Flood's main view | after step 3 |
| 5 | Detail view | after step 4 |
| 6 | Flood as default, documentation | after step 5 |

## Global Constraints

- The probe lives on the local branch `probe/flood` in the worktree `~/.cache/scratch/oxytide-probe`. It is never pushed and never merged. Only the results reach `feat/design-themes`.
- Build and test commands run in the devshell: `nix --extra-experimental-features 'nix-command flakes' develop <worktree> -c <command>`, without a `cd` before it.
- Baseline and probe are measured from the same binary, built with `CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true cargo build --release` (the demo mode only exists with debug assertions).
- No new dependencies.
- Never start, stop or measure the Oxytide that is installed on the machine. Test instances use `OXYTIDE_DEMO=1` and their own `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME` and `XDG_RUNTIME_DIR` (mode 0700), with an absolute `WAYLAND_DISPLAY`. Stop them by the PID that was started.
- Test windows must not change the visible workspace. Before the first start: `hyprctl eval 'hl.window_rule({ name = "oxytide-test", enabled = true, match = { class = "^(oxytide)$" }, workspace = "special:perf silent", float = true })'`. At the end the same call with `enabled = false`.
- Commits follow Conventional Commits and carry no co-author or generated-by lines. Comments only where the code cannot say it.
- Every command gets a timeout. Large files go to `~/.cache/scratch/`, not `/tmp`.

## What counts as passed

| Question | Passed if |
|----------|-----------|
| Colour swap | At sample points the flooded ground is `light` and the ground right of the front is `dark`, each within 2 of 255 per channel; covers are unchanged |
| Song change | For 1.1 seconds the old flood is in the old colours over the new ground |
| Main view CPU | At most 1.5 × `today-main` (playing row in view) |
| Detail view CPU | At most 1 × `today-full` |
| Paused | No more than 3 frames per second once settled |
| Not visible on Wayland | Noticed within 2 seconds, and back to full speed within 1 second after the window is shown |

## Review Focus

1. A window at 125 % or 150 % interface size: the flood lies exactly on the interface and is not shifted or scaled (Task 2, `the_flood_fits_at_150_percent`).
2. Resizing the window while it plays: the framebuffer copy follows the size, without a stretched or black frame (Task 2, resize check).
3. A cover whose `dark` and `light` are almost equal: the swap does not divide by zero and shows no noise (Task 2, `a_grey_pair_does_not_divide_by_zero`).
4. Closing the detail view while it is still opening: the motion turns around where it is instead of jumping (Task 3, `closing_turns_around`).
5. Paused music on a hidden window: no callback is awaited while nothing is drawn, so a paused window is not mistaken for a hidden one (Task 4, `nothing_pending_is_not_hidden`).

---

### Task 1: Worktree, long demo playlist and baseline

**Files:**
- Create: `probe/measure.sh`
- Modify: `src/demo.rs` (`tracks_for`), `src/app.rs` (`App::update`)

**Interfaces:**
- Produces: `probe/measure.sh <binary> <scene>...`, printing one line per scene: `<scene> cpu=<percent of one core> fps=<frames per second>`. Scenes: `today-main`, `today-main-away`, `today-full`, `today-paused`, and from Task 2 on `flood`, `flood-kept`, `detail`, `flood-paused`.
- Produces: with `OXYTIDE_FPS=1` the app logs `fps <n>` once a second at `info`.

- [ ] **Step 1: Create the worktree**

```bash
git -C ~/git/others/oxytide worktree add -b probe/flood ~/.cache/scratch/oxytide-probe feat/design-themes
```

- [ ] **Step 2: Let the demo playlist be 500 songs long**

`OXYTIDE_DEMO_TRACKS=<n>`: in `tracks_for`, `"liked"` returns `n` tracks by repeating `pick_tracks("liked", 36)`. Repeated tracks get new ids (`id + 1_000_000 * round`), so rows do not share an egui id. Without the variable nothing changes.

- [ ] **Step 3: Count frames**

In `App::update`, under `#[cfg(debug_assertions)]`, count calls and log `fps <n>` once a second if `OXYTIDE_FPS` is set.

- [ ] **Step 4: Write `probe/measure.sh`**

Per scene: start the binary with the environment from the constraints, `OXYTIDE_SIZE=1440x900`, `OXYTIDE_DEMO_TRACKS=500`, `OXYTIDE_FPS=1`, `RUST_LOG=oxytide=info`; wait 8 seconds; read `utime + stime` from `/proc/<pid>/stat` twice, 10 seconds apart; average the logged `fps` of that time; stop the PID. Print the current step with a time. Scene variables:

| Scene | Variables |
|-------|-----------|
| `today-main` | `OXYTIDE_SHOT_OPEN=0 OXYTIDE_SHOT_PLAY=1` |
| `today-main-away` | as above, with a scroll that moves the playing row out of view (`OXYTIDE_PROBE_SCROLL=4000`, added to the main scroll area) |
| `today-full` | `today-main` plus `OXYTIDE_SHOT_NOW=1` |
| `today-paused` | `OXYTIDE_SHOT_OPEN=0` |
| `flood`, `flood-kept`, `detail`, `flood-paused` | `OXYTIDE_PROBE=<scene>` |

- [ ] **Step 5: Measure the baseline twice, in the order given and reversed**

Run: `probe/measure.sh target/release/oxytide today-main today-main-away today-full today-paused`
Expected: `fps` close to 30, 7, 60 and 2. If a value is far off, the scene does not show what it should: take a screenshot with `OXYTIDE_SHOT` and correct the scene before going on. The two CPU values of a scene differ by less than 15 %, otherwise measure a third time and use the median.

- [ ] **Step 6: Commit**

```bash
git commit -am "chore(probe): measure today's views with 500 demo songs"
```

---

### Task 2: Flood main view

**Files:**
- Create: `src/probe.rs`, `src/probe_gl.rs`, `probe/check_pixels.py`
- Modify: `src/main.rs` (modules, debug builds only), `src/app.rs` (`App::update`: after `self.shortcuts(ctx)`, call `self.probe(ctx)` and return if it is on)
- Test: in `src/probe.rs`

**Interfaces:**
- Produces, in `src/probe.rs`:

```rust
pub struct Duo { pub dark: [f32; 3], pub mid: [f32; 3], pub light: [f32; 3] }   // 0‥1, as stored in the framebuffer
pub struct Beat { pub bpm: f32, pub seed: u32 }
impl Beat {
    pub fn kick(&self, t: f32) -> f32;              // 0‥1
    pub fn band(&self, t: f32, k: usize) -> f32;    // 0‥1, k in 0..8
}
pub fn duo_from(palette: [Color32; 3]) -> Duo;
pub fn front(y: f32, h: f32, pos: f32, time: f32, live: f32, beat: &Beat) -> f32;
pub fn flood_mesh(edge: &[(f32, f32)], holes: &[Rect]) -> Vec<Pos2>;    // edge: (x, y) from top to bottom; triangles
pub fn swap(pixel: [f32; 3], ground: &Duo, flood: &Duo) -> [f32; 3];
```

- Produces, in `src/probe_gl.rs`: `pub struct Flood` with `pub fn paint(&self, painter: &egui::Painter, screen: Rect, mesh: Vec<Pos2>, ground: Duo, flood: Duo)`, built like `Cover3d` (`Arc<Mutex<GpuState>>`, set up in the first callback).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_paused_front_is_straight() {
    let b = Beat { bpm: 112.0, seed: 1 };
    assert!((0..90).all(|i| front(i as f32 * 10.0, 900.0, 60.0, 3.0, 0.0, &b) == 0.0));
}
#[test]
fn the_front_stays_within_its_reach() {
    let b = Beat { bpm: 112.0, seed: 1 };
    for t in 0..2000 { for y in (0..900).step_by(30) {
        assert!(front(y as f32, 900.0, t as f32 * 0.05, t as f32 * 0.05, 1.0, &b).abs() <= 115.0);
    } }
}
#[test]
fn dark_and_light_change_places() {
    let d = Duo { dark: [0.1, 0.05, 0.2], mid: [0.5, 0.2, 0.5], light: [0.95, 0.85, 0.45] };
    let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);
    assert!(near(swap(d.dark, &d, &d), d.light));
    assert!(near(swap(d.light, &d, &d), d.dark));
}
#[test]
fn a_grey_pair_does_not_divide_by_zero() {
    let g = Duo { dark: [0.4; 3], mid: [0.4; 3], light: [0.4; 3] };
    assert!(swap([0.4; 3], &g, &g).iter().all(|v| v.is_finite()));
}
#[test]
fn the_mesh_leaves_out_covers() {
    let edge: Vec<_> = (0..=10).map(|i| (100.0, i as f32 * 10.0)).collect();
    let hole = Rect::from_min_max(pos2(20.0, 25.0), pos2(60.0, 55.0));
    assert!((area(&flood_mesh(&edge, &[hole])) - (100.0 * 100.0 - 40.0 * 30.0)).abs() < 0.5);
    let across = Rect::from_min_max(pos2(80.0, 0.0), pos2(200.0, 100.0));
    assert!((area(&flood_mesh(&edge, &[across])) - 80.0 * 100.0).abs() < 0.5);
}
```

`area` is a test helper: the summed area of the triangles.

- [ ] **Step 2: Run them to make sure they fail**

Run: `cargo test --locked probe::`
Expected: does not compile, `front` and the others are missing.

- [ ] **Step 3: Implement the functions**

`front` is the formula under "Front" in the spec, times `live` (1 playing, 0 paused). `kick` and `band` are invented but repeatable: a sharp rise and an exponential fall per beat, `band` with a hash per half or quarter beat. `swap` is `t = clamp(dot(p − dark, light − dark) / max(|light − dark|², 1e-4), 0, 1)` with the ground's colours, then `mix(flood.light, flood.dark, t)`. `flood_mesh` cuts the height at every edge point and at the top and bottom of every hole, and takes the holes' x ranges out of each strip.

- [ ] **Step 4: Run them to make sure they pass**

Run: `cargo test --locked probe::`
Expected: 5 passed.

- [ ] **Step 5: Draw the main view**

`App::probe` draws the arrangement of the spec's section "Main view: Flood" with fixed rectangles: navigation, song rows of the open playlist through the existing cached list (only visible rows), cover, a line of lyrics, title, artist, time, icons. Only `dark`, `light` and `gamma_multiply` mixes of them are used. Fonts: the current one, the probe does not judge type. The rectangles of all covers are collected as holes. The view repaints every 33 ms while playing, and no more once `live` has reached 0.

- [ ] **Step 6: Draw the flood**

`Flood::paint`: copy the framebuffer into a texture of the window's pixel size (`glCopyTexSubImage2D`; make it again when the size changes), then draw the mesh with a fragment shader that does what `swap` does. Use `info.pixels_per_point` and `screen_size_px`, not the window size in points. Leave GL state as `Cover3d` does.

- [ ] **Step 7: Song change**

When the song changes, the ground takes the new `Duo` at once; for 1.1 seconds the flood keeps the old one while its front moves to −60 points with a smoothstep.

- [ ] **Step 8: Write `probe/check_pixels.py` and check real pixels**

`check_pixels.py <png> <scale> <dark> <light> <front-x>` reads points of plain ground at 20 %, 50 % and 80 % of the height, 150 points left and right of the front and away from text and covers, and fails if one is off by more than 2 of 255. The probe logs `dark`, `light`, the front's x and the cover's rectangle when the screenshot is taken.

Run it for: 1440 × 900 at 100 %; the same at 150 % (`the_flood_fits_at_150_percent`, `OXYTIDE_SHOT_SCALE=1.5`); half a second after a song change (flood in the old colours).
Expected: `ok` three times. Look at all three pictures as well: smooth text edges, covers in their own colours, no line at the front.

- [ ] **Step 9: Resize check**

Start the scene `flood`, and change the window's size ten times with `hyprctl dispatch resizewindowpixel`, one second apart, with a screenshot (`nix shell nixpkgs#grim -c grim`, on the window's area) after each. The window has to be on a visible workspace for this, so ask the user for a moment that suits them first.
Expected: no black or stretched picture, no GL error in the log.

- [ ] **Step 10: Commit**

```bash
git add src/probe.rs src/probe_gl.rs probe src/main.rs src/app.rs
git commit -m "chore(probe): flood main view"
```

---

### Task 3: Opening and relief

**Files:**
- Modify: `src/probe.rs`, `src/probe_gl.rs`

**Interfaces:**
- Consumes: `Beat`, `Duo`, `front`, and the framebuffer copy from Task 2.
- Produces:

```rust
pub struct Opening { pub now: f32, pub goal: f32 }                      // 0 closed, 1 open
impl Opening { pub fn step(&mut self, dt: f32) -> bool; }               // true while it moves
pub fn opening_edges(now: f32, front_x: f32, width: f32) -> (f32, f32); // left and right edge, without the wave
pub fn block_height(lum: f32, ring: f32, band: f32) -> f32;
```

- In `src/probe_gl.rs`: `pub struct Relief` with `paint(&self, painter, area: Rect, cover: egui::TextureId, rings: [f32; 48], bands: [f32; 8], live: f32, mouse: Vec2)`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn it_opens_from_the_front_to_both_sides() {
    let (l, r) = opening_edges(0.0, 500.0, 1440.0);
    assert!((l - 500.0).abs() < 1.0 && (r - 500.0).abs() < 1.0);
    let (l, r) = opening_edges(1.0, 500.0, 1440.0);
    assert!(l <= -80.0 && r >= 1440.0 + 80.0);
}
#[test]
fn it_is_open_after_about_a_second() {
    let mut o = Opening { now: 0.0, goal: 1.0 };
    let mut t = 0.0;
    while o.step(1.0 / 60.0) { t += 1.0 / 60.0; }
    assert!(o.now == 1.0 && t < 1.5);
}
#[test]
fn closing_turns_around() {
    let mut o = Opening { now: 0.0, goal: 1.0 };
    for _ in 0..15 { o.step(1.0 / 60.0); }
    let before = o.now;
    o.goal = 0.0;
    o.step(1.0 / 60.0);
    assert!(o.now < before && before - o.now < 0.08);
}
#[test]
fn blocks_follow_the_spec() {
    assert!((block_height(0.5, 0.0, 0.0) - 0.03).abs() < 1e-6);
    assert!((block_height(1.0, 1.0, 1.0) - (0.03 + 0.4 * 1.3 + 0.36)).abs() < 1e-6);
}
```

- [ ] **Step 2: Run them to make sure they fail**

Run: `cargo test --locked probe::`
Expected: does not compile, `Opening` and the others are missing.

- [ ] **Step 3: Implement the functions and run the tests**

`Opening::step`: `now += (goal − now) · min(1, 4.2 dt)`, and it snaps to the goal within 0.004. `opening_edges` uses the smoothstep of `now` and reaches 90 points beyond the window.

Run: `cargo test --locked probe::`
Expected: 9 passed.

- [ ] **Step 4: Relief**

One instanced draw of 88 × 88 blocks with top, left, right, front and back (30 vertices each), after the spec's sections "Relief" and "Block height". Try blocks sorted from back to front first, since that needs no change to `NativeOptions`. If the tilt and turn make the sorting visibly wrong, set `depth_buffer: 24` and clear the depth in the callback. Write down which one it was. The cover's texture is sRGB (`srgb_textures` in `Gpu::new`), so convert as `cover3d.rs` does.

- [ ] **Step 5: Detail scene and opening**

`OXYTIDE_PROBE=detail` starts opened: relief, a waveform band with invented values, a line of lyrics and the playhead at 34 %, repainting every 16 ms. In the scene `flood`, a click on the bottom third opens it and Esc closes it. When the opening starts, keep the framebuffer copy of the main view, and draw it over the detail view outside the edges until `Opening::step` returns false.

- [ ] **Step 6: Look at it**

Screenshots at `now` = 0, 0.25, 0.5 and 1 (`OXYTIDE_PROBE_OPEN=<now>` holds it there), and of the relief at rest and on a beat.
Expected: no seam between main view and opening; the front side of no block shows through another one; the paused relief is the plain cover, standing upright.

- [ ] **Step 7: Commit**

```bash
git commit -am "chore(probe): relief and the opening into the detail view"
```

---

### Task 4: Is the window visible on Wayland?

**Files:**
- Modify: `src/activation.rs`, `src/app.rs`
- Test: in `src/activation.rs`

**Interfaces:**
- Produces:

```rust
/// Asks the compositor when the next frame is wanted, and remembers how long it has not answered.
pub struct FrameWatch { /* connection, queue, surface, state */ }
impl FrameWatch {
    /// # Safety: `surface` belongs to a window that stays open as long as this value lives.
    pub unsafe fn new(surface: Surface) -> Result<Self, String>;
    /// Call before the picture is presented: asks for a callback if none is pending.
    pub fn before_present(&mut self, now: Instant);
    /// Call every frame: takes in answers and says if the window is hidden.
    pub fn hidden(&mut self, now: Instant) -> bool;
}
pub struct Pending(Option<Instant>);
impl Pending {
    pub fn asked(&mut self, now: Instant);     // keeps the first time if one is pending
    pub fn answered(&mut self);
    pub fn hidden(&self, now: Instant) -> bool; // pending for more than one second
}
```

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn nothing_pending_is_not_hidden() {
    let t = Instant::now();
    assert!(!Pending(None).hidden(t + Duration::from_secs(60)));
}
#[test]
fn a_second_without_an_answer_is_hidden() {
    let t = Instant::now();
    let mut p = Pending(None);
    p.asked(t);
    p.asked(t + Duration::from_millis(900));
    assert!(!p.hidden(t + Duration::from_millis(900)));
    assert!(p.hidden(t + Duration::from_millis(1100)));
    p.answered();
    assert!(!p.hidden(t + Duration::from_millis(1200)));
}
```

- [ ] **Step 2: Run them to make sure they fail**

Run: `cargo test --locked activation::`
Expected: does not compile, `Pending` is missing.

- [ ] **Step 3: Implement**

As in `activate`: a guest connection from the window's display and the surface by its pointer, but both are kept. The callback comes from `wl_surface.frame` on an event queue of its own; the buffer swap that follows commits it. `hidden` calls `dispatch_pending`, because winit already reads the socket. Drop the `FrameWatch` before the window closes, next to where `closed_surface` is set.

- [ ] **Step 4: Run the tests**

Run: `cargo test --locked activation::`
Expected: all pass, the new ones included.

- [ ] **Step 5: Use it in the probe**

While hidden: no `request_repaint` for motion, only the 500 ms wake-up. Log `hidden` and `visible` with the time when it changes. `OXYTIDE_PROBE_ALWAYS=1` switches the check off, because the measuring script runs on a hidden workspace.

- [ ] **Step 6: Try it on Hyprland**

With the scene `flood` playing, and without the workspace rule: show the window, move it to `special:perf` silently, wait 10 seconds, and bring it back. Then cover it completely with another window, once tiled in fullscreen and once floating. This moves windows on the visible desktop, so ask the user for a moment that suits them first.
Expected: `hidden` within 2 seconds after moving it away, about 2 frames per second while hidden, `visible` within 1 second after it is back, and no hang or Wayland error. Whether a covered window counts as hidden is the compositor's choice; write down what it does.

- [ ] **Step 7: Commit**

```bash
git commit -am "chore(probe): notice a hidden window through frame callbacks"
```

---

### Task 5: Measure, judge, write down

**Files:**
- Modify: `src/probe.rs` (only if step 2 needs it), `docs/superpowers/specs/2026-12-23-design-themes-design.md` on `feat/design-themes`

**Interfaces:**
- Consumes: `probe/measure.sh` and all scenes.
- Produces: the section "Probe results" in the spec, which the plan for step 2 starts from.

- [ ] **Step 1: Measure all scenes twice, once in reverse order**

Run: `OXYTIDE_PROBE_ALWAYS=1 probe/measure.sh target/release/oxytide today-main flood today-full detail today-paused flood-paused`
Expected: one line per scene. The same rule for spread as in Task 1 applies.

- [ ] **Step 2: Only if `flood` needs more than 1.5 × `today-main`: the kept picture**

Scene `flood-kept`: the interface is laid out every 150 ms, or at once after input, and kept as the framebuffer copy. The frames between draw only that copy and the flood. Measure it like the others.

- [ ] **Step 3: Let the user see it**

Start the probe visibly for the user, with the scene `flood`, and ask for a verdict on the motion, the opening and the relief. Numbers alone do not decide this.

- [ ] **Step 4: Write "Probe results" into the spec**

On `feat/design-themes`, before "Order of work": the table from "What counts as passed" with the measured values, the machine and its graphics card, depth buffer or sorting, whether the kept picture is needed, what Hyprland does with covered windows, and every place where the design has to change. Correct those places in the spec too.

- [ ] **Step 5: Commit the results**

```bash
git -C ~/git/others/oxytide commit -m "docs: results of the flood and relief probe" docs/superpowers/specs/2026-12-23-design-themes-design.md
```

- [ ] **Step 6: Decide**

All rows passed and the user likes it: write the plan for step 2. A row failed: stop and discuss the design with the user, with the numbers.

- [ ] **Step 7: Clean up after the decision**

Switch the Hyprland rule off, stop every test instance by its PID, remove the scratch XDG folders. Keep the branch `probe/flood` until step 5 of the project is merged, because its shaders are the starting point there. Then remove the worktree and the branch.
