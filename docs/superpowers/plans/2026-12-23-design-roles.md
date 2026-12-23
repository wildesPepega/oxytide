# Design Roles Implementation Plan

**Goal:** Every colour, font family, corner radius, gap and border of the interface comes from one value, so that a theme can change them later. The app looks exactly the same as before.

**Architecture:** A new module `src/theme/` holds `Look`, a small `Copy` struct with one field per role. `Look::glass` builds today's look from the colours of the song. The interface reads the current one with `look()`. The constants in `src/ui.rs` (`TEXT_DIM`, `CARD`, `GAP` and the others) go away, so the compiler finds every place that used them.

**Tech Stack:** Rust, egui/eframe 0.31.

**Spec:** `docs/superpowers/specs/2026-12-23-design-themes-design.md`, step 2 of "Order of work" ("Roles for colours, fonts and shapes. The app looks the same as before.")

## Global Constraints

- The look does not change. "How we know it works" in the spec asks for pictures before and after; Task 5 compares them pixel by pixel.
- No new dependencies, no new settings, no change to `API.md` or the format of theme files. Those belong to step 3.
- The WinAMP look (`src/winamp/`, `src/app/winamp_view.rs`) is not touched.
- Work happens on the branch `feat/design-roles`, which starts from `feat/design-themes`, so the pull request also brings the design document. It is opened against `wildesPepega/oxytide` and not merged by us.
- CI runs `cargo test --workspace --locked`, `cargo check --package oxytide --no-default-features --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and `nix flake check -L`. All four pass at the end of every task except `nix flake check`, which is run once in Task 5.
- Build and test commands run in the devshell: `nix --extra-experimental-features 'nix-command flakes' develop <repo> -c <command>`, without a `cd` before it.
- Never start, stop or measure the Oxytide that is installed on the machine. Test instances use `OXYTIDE_DEMO=1` and their own `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME` and `XDG_RUNTIME_DIR` (mode 0700), with an absolute `WAYLAND_DISPLAY`. Stop them by the PID that was started.
- Test windows open on a hidden workspace: `hyprctl eval 'hl.window_rule({ name = "oxytide-test", enabled = true, match = { class = "^(oxytide)$" }, workspace = "special:perf silent", float = true })'`, and the same call with `enabled = false` at the end.
- Conventional Commits, no co-author or generated-by lines. Comments only where the code cannot say it.
- Every command gets a timeout. Large files go to `~/.cache/scratch/`, not `/tmp`.

## What stays as it is

These are not roles, and the reviewer should not ask for them:

- Colours that lie on a cover: the black veil under a play button, the white icon on it, the text over the login picture.
- Colours computed from a cover (`palette`, `theme_for`, `liked_colors`, the wallpaper, `src/cover3d.rs`).
- `DEFAULT_ACCENT`, `DEFAULT_TINT` and `DEFAULT_PALETTE`, the fallbacks for a song without a cover.
- Font sizes. In the new format they belong to the single elements, which arrive in step 3.
- Circles (avatar, round buttons) and corners computed from a size, such as `img / 2.0` for an artist.

## Review Focus

1. The song changes while the app runs: accent and panels still glide, because `look()` is read anew in every frame and never kept (Task 1, `the_look_follows_the_song`).
2. A colour theme from `examples/themes/` is chosen: accent, panels and wallpaper are the same as before (Task 1, `glass_keeps_the_colours_of_theme_files`).
3. A radius of 0, which Flood will use: no control keeps a rounded corner, and nothing divides by zero (Task 3, `a_radius_of_zero_makes_everything_square`).
4. Icons inside bold text and titles: the glyphs of the icon font still appear and do not turn into boxes (Task 4, `every_face_has_the_icons`).
5. The window is closed to the tray and opened again: the look is there from the first frame (Task 5, last comparison).

---

### Task 1: `Look` and its Glass version

**Files:**
- Create: `src/theme/mod.rs`
- Modify: `src/main.rs` (module), `src/ui.rs:36-137` (`Theme`, `set_theme`, `accent` and the panel functions)
- Test: in `src/theme/mod.rs`

**Interfaces:**
- Consumes: `ui::Theme { accent, tint, light }`, which stays the name for the colours of a song.
- Produces, in `src/theme/mod.rs`:

```rust
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub background: Color32,   // was BG
    pub on_accent: Color32,    // BG where it is ink on the accent
    pub text: Color32,
    pub text_dim: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub line: Color32,
    pub edge: Color32,
    pub glare: Color32,        // what "lighter" mixes towards, white today
    pub accent: Color32,
    pub accent_dim: Color32,
    pub panel: Color32,
    pub panel_clear: Color32,
    pub panel_solid: Color32,
    pub danger: Color32,
    pub warn: Color32,
    pub ok: Color32,
    pub radius: f32,           // 16
    pub gap: f32,              // 12
    pub border: f32,           // 1
}

impl Look {
    pub fn glass(song: ui::Theme) -> Self;
    /// A grey between background and text, 0 to 255.
    pub fn tone(&self, grey: u8) -> Color32;
}

pub fn look() -> Look;
pub fn set_look(look: Look);
```

- [ ] **Step 1: Take the pictures of the old look**

Before any change, build the debug binary of `feat/design-themes` and keep it as `~/.cache/scratch/roles/before`. Write `~/.cache/scratch/roles/shots.sh <binary> <folder>` (not part of the repo). It takes these pictures at 1440 × 900 with `OXYTIDE_SHOT`, four at a time, without music except for the two marked ones:

| Picture | Variables |
|---------|-----------|
| `home` | none |
| `liked` | `OXYTIDE_SHOT_OPEN=0` |
| `library-open`, `library-closed` | `OXYTIDE_SHOT_SIDEBAR=open` / `closed` |
| `search` | `OXYTIDE_SHOT_SEARCH=neon` |
| `artist` | `OXYTIDE_SHOT_ARTIST=<id of a demo artist>` |
| `playing` (music) | `OXYTIDE_SHOT_OPEN=0 OXYTIDE_SHOT_PLAY=1 OXYTIDE_SHOT_QUEUE=1` |
| `now` (music) | `OXYTIDE_SHOT_OPEN=0 OXYTIDE_SHOT_PLAY=1 OXYTIDE_SHOT_NOW=1` |
| `edit`, `update` | `OXYTIDE_SHOT_EDIT=1`; `OXYTIDE_SHOT_UPDATE=1` with the click that opens the release notes (`OXYTIDE_SHOT_CLICK`) |
| `profile` | `OXYTIDE_SHOT_PROFILE=1` |
| `settings-*` | `OXYTIDE_SHOT_SETTINGS=1` with every value of `OXYTIDE_SHOT_TAB`, the equaliser included |
| `dialog-*` | every value of `OXYTIDE_SHOT_DIALOG` |
| `rewind`, `login`, `toast` | the variable of the same name |
| `theme` | `OXYTIDE_SHOT_THEME` with `examples/themes/sunset.toml` in the themes folder |
| `small` | `OXYTIDE_SIZE=960x600 OXYTIDE_SHOT_OPEN=0` |

Run it twice with the old binary and compare the two runs with `compare -metric AE` from ImageMagick. Pictures that differ between two runs of the same binary contain something that moves. Give them a fixed time with `OXYTIDE_SHOT_AT` or a longer `OXYTIDE_SHOT_WAIT`. If a picture still differs, write down by how many pixels; that number is its limit in the later comparisons.
`playing` and `now` always move, so they are compared by eye, side by side.

Expected: two folders with the same files, and a list with one limit per picture, most of them 0.

- [ ] **Step 2: Write the failing tests**

```rust
#[test]
fn glass_is_todays_look() {
    let l = Look::glass(ui::Theme::default());
    assert_eq!(l.background, Color32::from_rgb(11, 12, 18));
    assert_eq!(l.on_accent, l.background);
    assert_eq!(l.text, Color32::from_rgb(222, 228, 246));
    assert_eq!(l.text_dim, Color32::from_rgb(150, 156, 180));
    assert_eq!(l.card, ui::glass(14, 255, 255, 255));
    assert_eq!(l.card_hover, ui::glass(30, 255, 255, 255));
    assert_eq!(l.line, ui::glass(34, 255, 255, 255));
    assert_eq!(l.edge, ui::glass(40, 255, 255, 255));
    assert_eq!(l.glare, Color32::WHITE);
    assert_eq!(l.danger, Color32::from_rgb(243, 139, 168));
    assert_eq!(l.warn, Color32::from_rgb(249, 226, 175));
    assert_eq!(l.ok, Color32::from_rgb(166, 227, 161));
    assert_eq!(l.panel_solid, Color32::from_rgb(20, 21, 32));
    assert_eq!((l.radius, l.gap, l.border), (16.0, 12.0, 1.0));
    assert_eq!(l.tone(120), Color32::from_gray(120));
}

#[test]
fn the_look_follows_the_song() {
    let red = ui::Theme { accent: Color32::RED, ..Default::default() };
    set_look(Look::glass(red));
    assert_eq!(look().accent, Color32::RED);
    set_look(Look::glass(ui::Theme::default()));
    assert_eq!(look().accent, ui::DEFAULT_ACCENT);
}

#[test]
fn bright_covers_get_more_opaque_panels() {
    let at = |light| Look::glass(ui::Theme { light, ..Default::default() });
    assert_eq!((at(0.0).panel.a(), at(1.0).panel.a()), (178, 226));
    assert_eq!((at(0.0).panel_clear.a(), at(1.0).panel_clear.a()), (118, 188));
}
```

`glass_keeps_the_colours_of_theme_files` reads the three files in `examples/themes/`, passes `parse(..).theme()` to `Look::glass` and compares `accent`, `panel` and `panel_solid` with values written down from the old functions before they are removed.

- [ ] **Step 3: Run them to make sure they fail**

Run: `cargo test --locked theme::`
Expected: does not compile, `Look` is missing.

- [ ] **Step 4: Implement `Look`**

The current look sits in a `thread_local!` `Cell<Look>`, because only the interface's thread draws, and tests that run side by side do not disturb each other. It starts as `Look::glass(Theme::default())`. `ui::set_theme(theme)` becomes `set_look(Look::glass(theme))`. `ui::accent()`, `accent_dim()`, `panel()`, `panel_clear()` and `panel_solid()` read from `look()` for now, and `ACCENT_BITS`, `TINT_BITS` and `LIGHT_BITS` go away. `WALL_BITS` stays, because it belongs to the wallpaper.

- [ ] **Step 5: Run the tests**

Run: `cargo test --workspace --locked`
Expected: all pass, the tests in `ui::theme_tests` included.

- [ ] **Step 6: Commit**

```bash
git commit -m "refactor(theme): keep the look of the interface in one value"
```

---

### Task 2: Colours

**Files:**
- Modify: `src/ui.rs`, `src/app.rs`, `src/app/eq_view.rs`, `src/app/jam_view.rs`, `src/app/settings_kit.rs`, `src/app/settings_view.rs`, `src/app/themes_ui.rs`, `src/login.rs`, `src/lyrics.rs`, `src/markdown.rs`

**Interfaces:**
- Consumes: `look()` and the fields of `Look` from Task 1.
- Produces: no `pub const` colour in `src/ui.rs` except `DEFAULT_ACCENT`, and no `accent()`, `accent_dim()`, `panel()`, `panel_clear()` or `panel_solid()`. Every caller uses `look().<role>`.

- [ ] **Step 1: Remove the constants and functions**

Delete `BG`, `CARD`, `CARD_HOVER`, `LINE`, `EDGE`, `TEXT`, `TEXT_DIM`, `DANGER`, `WARN`, `OK` and the five functions.

Run: `cargo check --package oxytide`
Expected: errors at every use, about 500 in all.

- [ ] **Step 2: Replace them**

One name each, as in the comments of `Look`. `BG` needs a decision per place: `on_accent` where it colours text or an icon on the accent, `background` everywhere else. A function that reads more than two roles starts with `let l = look();`.

- [ ] **Step 3: Replace the literals that belong to the interface**

| Place | Becomes |
|-------|---------|
| `lerp_color(x, Color32::WHITE, k)` in `src/ui.rs` | `lerp_color(x, l.glare, k)` |
| `Color32::from_rgba_unmultiplied(255, 255, 255, 42)` in `apply_visuals` | the same function with the channels of `l.glare` |
| `w.active.fg_stroke` in `apply_visuals` | `l.glare` |
| `Color32::from_gray(n)` in `src/app/eq_view.rs` | `l.tone(n)` |
| `with_alpha(Color32::WHITE, 20)` in `src/markdown.rs` | `with_alpha(l.glare, 20)` |

- [ ] **Step 4: Check what is left**

Run: `grep -nE 'Color32::(from_|WHITE|BLACK)' src/app.rs src/app/{eq_view,jam_view,settings_kit,settings_view,themes_ui}.rs src/login.rs src/lyrics.rs src/markdown.rs src/ui.rs`
Expected: only the kinds of places listed under "What stays as it is", the shadows in `apply_visuals`, measuring calls that draw nothing, and tests. Go through the list line by line.

- [ ] **Step 5: Run tests and clippy, take the pictures**

Run: `cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, then `shots.sh` with the new binary, compared with the old pictures.
Expected: everything passes, no picture above its limit.

- [ ] **Step 6: Commit**

```bash
git commit -m "refactor(ui): take all colours from the look"
```

---

### Task 3: Shapes

**Files:**
- Modify: `src/theme/mod.rs`, and the files of Task 2
- Test: in `src/theme/mod.rs`

**Interfaces:**
- Consumes: `Look.radius`, `Look.gap`, `Look.border`, `Look.edge`.
- Produces:

```rust
impl Look {
    /// A corner that is `points` round where the cards have 16.
    pub fn round(&self, points: f32) -> CornerRadius;
    /// The corners of a button, field or chip `height` high (was `ui::corners`).
    pub fn pill(&self, height: f32) -> CornerRadius;
    /// The hairline around cards and controls.
    pub fn outline(&self) -> Stroke;
}
```

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn glass_keeps_todays_corners() {
    let l = Look::glass(ui::Theme::default());
    for n in [1.0, 3.0, 5.0, 8.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0] {
        assert_eq!(l.round(n), CornerRadius::from(n), "{n}");
    }
    assert_eq!(l.pill(44.0), CornerRadius::same(14));
    assert_eq!(l.pill(24.0), CornerRadius::same(8));
    assert_eq!(l.outline(), Stroke::new(1.0_f32, l.edge));
}

#[test]
fn a_radius_of_zero_makes_everything_square() {
    let l = Look { radius: 0.0, ..Look::glass(ui::Theme::default()) };
    assert_eq!(l.round(14.0), CornerRadius::ZERO);
    assert_eq!(l.pill(44.0), CornerRadius::ZERO);
}

#[test]
fn a_large_radius_stays_inside_the_control() {
    let l = Look { radius: 200.0, ..Look::glass(ui::Theme::default()) };
    assert_eq!(l.pill(24.0), CornerRadius::same(12));
    assert_eq!(l.round(16.0), CornerRadius::same(200));
}
```

- [ ] **Step 2: Run them to make sure they fail**

Run: `cargo test --locked theme::`
Expected: does not compile, `round` is missing.

- [ ] **Step 3: Implement**

`round(points)` is `points · radius / 16`, `pill(height)` is `height · 14 / 44 · radius / 16` but at most `height / 2`. Both are rounded and limited to 255.

- [ ] **Step 4: Use them everywhere**

Remove `GAP`, `CARD_RADIUS` and `corners`. Replace every fixed radius in `rect_filled`, `rect_stroke`, `corner_radius` and `paint_cover_r` with `round`. The radius 0 for full areas stays. `Stroke::new(1.0, EDGE)` becomes `outline()`. Other strokes, such as focus rings of 1.5 points and lines inside plots, keep their width. `apply_visuals` takes its corner radii from `round(14)`, `round(12)` and `round(10)`.

Run: `grep -nE 'CornerRadius::same\(|rect_filled\([^,]+, *[1-9]|corner_radius\([0-9]' src/app.rs src/app/*.rs src/login.rs src/lyrics.rs src/markdown.rs src/ui.rs`
Expected: only places in `winamp_view.rs`.

- [ ] **Step 5: Tests, clippy, pictures**

As in Task 2, step 5, with the same expectation.

- [ ] **Step 6: Commit**

```bash
git commit -m "refactor(ui): take corners, gaps and borders from the look"
```

---

### Task 4: Font families

**Files:**
- Modify: `src/ui.rs` (`setup_fonts`), `src/app.rs`, `src/app/*.rs` without `winamp_view.rs`, `src/login.rs`, `src/lyrics.rs`, `src/markdown.rs`
- Test: in `src/ui.rs`

**Interfaces:**
- Produces, in `src/ui.rs`:

```rust
/// Bold text: the family of the role "strong", with egui's emphasis colour.
pub fn strong(text: RichText) -> RichText;
/// Names of pages and songs: the family of the role "display".
pub fn display(text: RichText) -> RichText;
pub fn strong_family() -> FontFamily;    // FontFamily::Name("strong")
pub fn display_family() -> FontFamily;   // FontFamily::Name("display")
```

The role "text" is `FontFamily::Proportional`, so all other text needs no change. "strong" and "display" hold the same fonts as "text" for now.

- [ ] **Step 1: Write the failing test**

`every_face_has_the_icons`: run `setup_fonts` on a fresh `egui::Context`, start one frame, and check with `ctx.fonts(|f| f.has_glyphs(..))` that `icons::PLAY` and the letters "Aä" exist in the families Proportional, "strong" and "display" at 14 points.

- [ ] **Step 2: Run it to make sure it fails**

Run: `cargo test --locked every_face_has_the_icons`
Expected: FAIL, egui panics because the family "strong" is not bound to any fonts.

- [ ] **Step 3: Implement and use them**

`setup_fonts` adds both families with the list of `Proportional`. Then replace the 37 calls of `.strong()`: `display(..)` for the names of pages, songs, artists, playlists and the section titles from 18 points up, `strong(..)` for the rest. The code of a jam stays monospace.

Run: `grep -rn '\.strong()' src --include=*.rs`
Expected: only the two functions in `src/ui.rs` and the jam code in `src/app/jam_view.rs`.

- [ ] **Step 4: Tests, clippy, pictures**

As in Task 2, step 5, with the same expectation.

- [ ] **Step 5: Commit**

```bash
git commit -m "refactor(ui): name the font families by their role"
```

---

### Task 5: Prove that nothing changed

- [ ] **Step 1: Prove that the roles reach the screen**

In a throwaway worktree, change `Look::glass` to a `radius` of 0, a `text_dim` of pure red and "display" to the monospace font. Take the pictures `liked`, `now`, `settings-*` and `dialog-*` and look at them.
Expected: no rounded corner except circles and covers of artists, all secondary text red, all titles monospace. Anything else was missed in Tasks 2 to 4 and gets fixed there. Remove the worktree afterwards.

- [ ] **Step 2: Compare all pictures**

Take all pictures with the final binary and compare them with the old ones.
Expected: every picture within its limit from Task 1. Look at the pairs whose limit is not 0.

- [ ] **Step 3: Tray**

With the demo tray (`OXYTIDE_DEMO_TRAY`), close the window and open it again, and take a picture.
Expected: the same as before closing.

- [ ] **Step 4: CPU**

Measure `today-main` with the old and the new binary, both built with `CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true`, twice each in alternating order. `probe/measure.sh` from the branch `probe/flood` does this; it needs `OXYTIDE_FPS` and the long demo playlist, so cherry-pick commit `2fe8bbe` into two throwaway worktrees for it.
Expected: the new value is at most 5 % above the old one, or within the spread of the old one.

- [ ] **Step 5: All checks**

Run: the three cargo commands and `nix flake check -L`.
Expected: all pass.

- [ ] **Step 6: Open the pull request**

Push `feat/design-roles` to `origin` and open the pull request against `wildesPepega/oxytide`. It says that the look stays the same, how that was checked, and that it is the first of five pull requests from the design document in it.

- [ ] **Step 7: Clean up**

Switch the Hyprland rule off, stop every test instance by its PID, and remove `~/.cache/scratch/roles`.
