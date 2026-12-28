# Flood as the default: implementation plan

**Goal:** A user who has chosen no theme gets Flood, is told once where Glass
is, and loses nothing. `API.md` and the README describe the app as it then is,
and three more example designs show what the format can do.

**Architecture:** "No theme chosen" stays an empty string in the settings and is
resolved to Flood in one function. Nothing else about choosing changes: an
unknown or broken file still falls back to Glass, and a file that leaves out a
section still takes it from Glass. The note is a toast that is owed by a flag in
the settings; only a settings file from before this version owes it.

**Tech stack:** Rust, egui/eframe 0.31 (glow), TOML theme files, the demo mode
of debug builds for pictures.

**Spec:** `docs/superpowers/specs/2026-12-23-design-themes-design.md`, "Order of
work" item 6. Binding sections: "Goals", "Anti-goals", "What a file may leave
out", "Picking and copying", "Who gets which look after the update", "How we
know it works".

| Task | Commit | Pull request |
|---|---|---|
| 1. Example designs Sidecar, Songbook, Marquee | `feat(themes): three more example designs` | 1 |
| 2. The rest of `API.md` | `docs(api): defaults, limits and a checklist for designs` | 1 |
| 3. No choice is Flood | `feat(flood): Flood is the look without a choice` | 2 |
| 4. The note about the new look | `feat(flood): say once where Glass is` | 2 |
| 5. The settings of Glass | `fix(settings): say where the settings of Glass went` | 2 |
| 6. README, pictures, `API.md` for the default | `docs: Flood is the look Oxytide starts with` | 2 |

Tasks 1 and 2 do not depend on each other. Tasks 4 and 5 do not depend on each
other, and both need task 3. Task 6 needs tasks 1 and 3 to 5.

## Global Constraints

- **Nothing is lost.** The spec's first anti-goal is a function that exists
  today and cannot be reached in Flood. `nothing_is_lost_in_flood` checks this
  for 1440 × 900, 960 × 600, 700 × 500, 640 × 400 and 480 × 300. It must pass
  unchanged.
- **Glass is the old look.** No task changes `src/theme/glass.toml` or what a
  user sees who has picked Glass or a colour theme.
- `Settings.theme` is written only by a click in the picker, by *Copy this
  theme* and by `OXYTIDE_SHOT_THEME`. No code replaces an empty value.
- Texts in the app are sentences with a full stop, as the existing ones are.
- Pictures come from the demo mode of a debug build with a throwaway
  `XDG_CONFIG_HOME`, `XDG_CACHE_HOME` and `XDG_DATA_HOME`, never from an
  account. Without `OXYTIDE_SHOT_THEME` the demo shows the default.
- After every task: `cargo test --workspace --locked`,
  `cargo check --package oxytide --no-default-features --locked`,
  `cargo clippy --workspace --all-targets --locked -- -D warnings`, all in the
  dev shell of the flake. Before each pull request also `nix flake check`.

## Decisions the spec left to the plan

Each with the reason, what it costs if it is wrong, and what was rejected.

1. **A left-out section still comes from Glass.** The spec said it would come
   from the default, so from Flood. Version 1.5.0 shipped an `API.md` that says
   "comes from Glass", and a file written from it would turn into another
   design on the update. Flood's `[main]` also needs `recipe = "duo"`, which a
   file with its own `[colors]` may not have, and the reader checks that only
   for a `[main]` the file wrote itself. Cost if wrong: an author who wants
   Flood's views has to copy Flood instead of leaving sections out; changing
   the rule later would change existing files a second time. Rejected: Flood as the
   source, and choosing the source by the file's recipe (two rules to explain).
2. **Only "no choice" changes.** `files::chosen("")` is Flood. A chosen file
   that is missing or broken stays Glass, and so does the time until the themes
   folder has answered for a chosen file: most files are colour themes with
   Glass's arrangement, so Glass is the smaller jump. No choice needs no folder,
   so its first frame is already Flood. The way out is the picker, which offers
   both built-in looks in every window size. Cost if wrong: a user whose design
   file breaks sees Glass, not the default; one line in `choose` changes that.
   Rejected: writing `builtin:flood` into the settings at start (the user then
   has "chosen", and the next default could not reach them).
3. **The note.** It reads "New look: Flood. The one from before, Glass, is in
   Settings → Appearance → Theme." A settings file without the key
   `flood_noted` owes it; a missing file (new user), the tests and the demo do
   not. It is shown while the user is signed in, the WinAMP look is off, no
   theme is chosen, Flood is really drawn (shaders work) and the window is not
   hidden. It stays 12 s, since it is the only message that names a place. It
   counts as read when it has run its whole time; a message that replaces it
   only delays it. Where Glass is drawn because the shaders fail, nothing is
   said and it stays owed. Cost if wrong: a user who looks away for 12 s misses
   it; the picker is still where settings are expected. Rejected: a dialog
   (blocks the music for something that needs no answer) and a toast of the
   usual 3.6 s.
4. **Nothing extra for slow machines.** Without OpenGL 3.3 or ES 3.0 Flood
   already falls back to Glass with a note in the picker. On Mesa's software
   renderer (llvmpipe, 32 threads) the main view while playing took 216 % of
   one core in Flood and 247 % in Glass, one run of 10 s each; the spec has
   336 % against 1385 % for the detail view. So Glass would not help there. For
   a slow graphics card there is *Motion → Calm*. `App::attach` already reads the
   renderer's name (`relief::is_software`), which is where a rule would go.
   Cost if wrong: a user with a weak card starts in a look that stutters and
   has to find *Calm* or Glass alone. Rejected: Glass as the default on a
   software renderer (measured: it costs more), and switching by frame time
   (two looks flickering at the start, hard to test).
5. **Settings that only Glass uses** (backdrop, fluid gradient, reflection,
   foil, transition, depth blur) keep their values. Their rows are hidden in
   Flood, as they already are; one line on the page says so. Cost if wrong: one
   line too many. Rejected: showing the rows greyed out (six dead rows on the
   page of the default look).
6. **Three example designs:** Sidecar, Songbook and Marquee, described in task
   1. Drafts of all three were read without problems or warnings and looked at
   in 1440 × 900, 960 × 600 and 480 × 300.
7. **`API.md`:** the list of what is missing is in task 2. A test already keeps
   keys, words and complete examples in step with the reader. Task 2 adds tests
   for limits, list defaults and stand-alone sections. Not planned: a test for
   the problem texts that `API.md` quotes (they would have to be marked in the
   text). Cost: a quoted message can go stale.
8. **README:** the first picture shows the default. Details in task 6.
9. **Two pull requests.** The first has examples and reference and changes no
   behaviour. The second has the switch, the note, the settings line and the
   texts that are only true after the switch. The switch is the first commit of
   the second one, because the note and the pictures can only be tested with
   it. Reverting that one commit gives the old default back. Rejected: one
   pull request (the examples and 150 lines of reference would wait for the
   review of the switch), and the switch alone in a third one (a release
   between them would have a new look without the note).

## Review Focus

| What could bite | Expected | Test |
|---|---|---|
| A settings file from 1.5.0, theme empty | Flood, the note once, `theme` stays `""` | `no_choice_is_flood_and_stays_no_choice`, `an_updated_user_reads_the_note_once` |
| Update while signed out, or with the WinAMP look on | The note waits and comes when Flood is first seen | `the_note_waits_behind_sign_in_and_winamp` |
| Shaders fail | Glass, no note, picker says why, note still owed | `no_note_where_glass_is_shown` |
| The chosen file is broken or gone | Glass and the reason in the picker, not Flood | `a_broken_chosen_file_is_glass_not_the_default` |
| *Copy this theme* without a choice | `flood-copy.toml`, picked | `a_copy_of_no_choice_is_a_copy_of_flood` |
| The note in a 480 × 300 window, at 200 % size | All of it can be read, clear of the controls | `the_note_fits_the_smallest_window` |
| An example in a small window | Every function can be reached | `nothing_is_lost_in_the_examples` |

## Files

| File | Change |
|---|---|
| `examples/themes/sidecar.toml`, `songbook.toml`, `marquee.toml` | New (task 1) |
| `src/app/pieces/drawer.rs` | Tests only: the ways of the guard, one new guard (task 1) |
| `src/app/pieces/own_colors.rs`, `src/theme/files.rs` | Tests: the examples in the contrast check and the count (task 1) |
| `API.md` | Tasks 2 and 6 |
| `src/theme/read.rs` | Tests only (task 2) |
| `src/theme/files.rs` | `chosen`, `choose` (task 3) |
| `src/app/themes_ui.rs` | `theme_id`, picker, note (tasks 3, 4) |
| `src/app/test_app.rs`, tests that clear the theme | Pinned to Glass (task 3) |
| `src/config.rs`, `src/app.rs` | `flood_noted`, life of a toast (task 4) |
| `src/app/settings_view.rs` | One line, one changed help text (task 5) |
| `README.md`, `docs/screenshots/` | Task 6 |

---

## Task 1: Example designs Sidecar, Songbook, Marquee

**Files:** create the three files in `examples/themes/`; tests in
`src/app/pieces/drawer.rs`, `src/app/pieces/own_colors.rs:376`,
`src/theme/files.rs:846`.

Each file has `format = 2`, `name`, `author = "oxytide"`, a `description`, both
views, and comments only where a value would look arbitrary. All three keep the
controls, the queue button and the settings in every drawing.

**Sidecar.** "The song in a column on the left, the page beside it." For
people who like Glass's colours and want the song always in view. Colours
`source = "cover"`, `recipe = "glass"`; no `[fonts]`; radius, gap and border
10 / 10 / 1; `[main] background = "fluid"`, `padding = 10`. New here: the glass
recipe in another arrangement, a group that stacks the player as a column, and
an area (`bar`) that exists only in the narrow drawing.

```text
[main]     columns = ["clamp(240, 24vw, 340)", "1fr", "auto"]   rows = ["1fr"]
           layout  = "side page queue"
[main.side]  one column, rows = [same clamp, "auto", "auto", "auto", "20", "42", "1fr"]
           layout  = cover / title / artist / status / seek / controls / nav
[main.page]  "search settings" / "content content"
[[main.narrow]] below = 760:  "page page" / "bar bar", rows ["1fr", "64"]
[main.bar]   click = "detail";  "cover-small title-small controls-small"
[detail]   close tabs tabs / cover lyrics queue / title lyrics queue /
           artist lyrics queue / seek ×3 / controls ×3;  cover: effects = true
[[detail.narrow]] below = 760: close tabs / lyrics / title / seek / controls
```

`nav` is `style = "text"` with `show = ["home", "playlists", "mixes",
"library"]`; `status` shows `["quality", "crossfade", "jam"]` in the accent
colour; `side`, `page`, `queue` and `bar` have `background = "panel"`.

**Songbook.** "Light paper in the colours of the cover, with the lyrics beside
the page." For people who read along. Colours `source = "cover"`,
`recipe = "duo"`, with a light `dark` (`#f4f1ea`), `mid = "#8a6f4d"` and a dark
`light` (`#1d1a16`) for grey covers, one comment saying that in a light theme
"dark" is the paper; fonts Onest 400 / 600 / 700; 4 / 0 / 0. New here: a
light duo that follows the cover (Board's is fixed), `lyrics` as a column in
the main view, and a `timeline` with `playhead = "50%"` outside Flood.

```text
[main]     columns = ["auto", "1fr", "clamp(260, 32%, 460)"]   rows = ["60", "1fr", "76"]
           nav tools tools / nav content lyrics / bar bar bar
[main.tools] "home search settings"
[main.bar]   click = "detail", drag = "seek";  "cover words controls seek"
[[main.narrow]] below = 900:  tools / content / bar
[[main.narrow]] below = 640:  tools / content / bar-small   (cover, title, controls)
[detail]   rows = ["72", "1fr", "22vh", "46"]
           cover names levels close / lyrics ×4 / timeline ×4 / controls ×4
```

The draft of Songbook has three faults to remove. "Home" is there twice, in
`nav` and in `tools`: only the drawings without a `nav` keep it in `tools`. The
time is there twice, at the ends of the seek bar and to the right of it: once is
enough. At 960 × 600 the title in the bar shrinks to "…": the bar leaves it at
least 140 points, and the seek bar gives way first.

**Marquee.** "For a screen across the room: the song in large type, the list
at the side." Colours duo from the cover with dark fallbacks (`#101014`,
`#6b6b7a`, `#f2f2f5`); fonts Onest 400 / 700, display Unbounded 700;
0 / 0 / 0; `background = "dark"` in both views. New here: Flood's large type
with no flood, so it needs no shaders and is the one to copy where Flood falls
back to Glass; `time` in `size = "fit"`; `cover` with `click = "play"`; the
detail view shows one `lyrics` line (`style = "line"`, display font, size 56)
beside a cover with `effects = true`.

```text
[main]     columns = ["1fr", "clamp(280, 30%, 420)"]   rows = ["1fr", "24", "48"]
           stage side / seek seek / foot foot
[main.stage] rows = ["1fr", "18vh", "auto", "11vh"]:  cover / title / artist / time
[main.side]  "search settings" / "content content";  content: rows = "covers"
[main.foot]  "status controls";  seek: style = "line";  controls: style = "plain"
[[main.narrow]] below = 760:  side / seek / controls
[detail]   title title close / artist ×3 / cover lyrics lyrics / seek ×3 / foot ×3
[[detail.narrow]] below = 760: title close / artist / lyrics / seek / foot
```

**Tests**

- `the_example_themes_have_no_problems_and_no_warnings` (exists): the count
  becomes `assert_eq!(found.len(), 7)`.
- `nothing_is_lost_in_the_examples` in `drawer.rs`: for every file in
  `examples/themes/` that has a `format` line, and for the five windows of the
  global constraints, `assert_eq!(missed(|| with(&text, window)), [""; 0],
  "{name} {window:?}")`. It reads the folder, so a later example is covered
  without a change.
- `the_examples_show_the_title_of_the_song` in `drawer.rs`: for the three new
  files and the five windows, a song called "Midnight Skyline" has its title
  drawn in full or with at least 8 of its letters. Marquee's main view below 760
  has no title and is left out.
- The contrast check at `own_colors.rs:376` lists the three files beside Board.

The guard's 47 functions reach most things through the settings menu and the
"…" menu. A design with pieces of its own has no such entries, so today the
guard reports, for Board and for the drafts alike: "search", "search with the
keyboard", "the results of a search", "import", "the detail view", "the song's
menu", in Board also "home", "a playlist", "a new playlist", "the filter for
downloads" and "the jam", and a few more at 480 × 300. Board has never been
under this guard. What was looked at in a real window is there (the search
field, and the settings menu scrolled to "Sign out"); the rest the guard has to
show. So `settings_menu`, `more` and `on_page` learn the other way: a `search`
piece (click, type, and the typed text counts where the piece is), a `home`
piece, a `nav` that is not text, an area with `click = "detail"`, and the right
button on a group for the song's menu. Board must pass the new guard too.

- [ ] Write `nothing_is_lost_in_the_examples` with Board alone. Run it.
      Expected: FAIL, with the functions named above.
- [ ] Teach the three helpers the other ways until Board passes.
      `the_smallest_theme_reaches_everything` and `nothing_is_lost_in_flood`
      still pass unchanged.
- [ ] Add the three files. Run the guard, the count and the contrast check.
      Where a function is missed, change the design, not the guard.
- [ ] Take pictures of each design: main view at 1440 × 900, 960 × 600 and
      480 × 300, detail view at 1440 × 900 and 480 × 300, and the settings menu
      open and scrolled to its end at 480 × 300. These 18 pictures are shown
      to the maintainer before the pull request is opened.
- [ ] Run the suite. Commit.

## Task 2: The rest of `API.md`

**Files:** `API.md`; tests in `src/theme/read.rs` beside
`the_documentation_knows_every_key`.

**Docs** (all true before the switch)

- Below "Example themes to copy from": a table of the seven files with kind
  (whole design or colour theme) and one line on what each shows, using the
  "New here" points of task 1.
- "Whole designs", the sentence on left-out sections becomes: "If `[colors]`,
  `[shape]`, `[main]` or `[detail]` is missing, that whole section comes from
  Glass, whichever look Oxytide starts with. To build on Flood, pick Flood and
  press *Copy this theme*. A missing `[fonts]` is the default font in weight
  400, a missing `[motion]` is `amount = 1`."
- "Fonts": say that `weight` is `400` for `strong` and `display` too, so
  `strong = { family = "Onest" }` is not bold; show `weight = 600`.
- "Sizes": decimals are allowed, negative numbers are not, `fr` must be above
  0, `clamp()` takes three lengths in one unit with the smallest first, and
  every row of a `layout` has the same number of cells.
- "Problems and limits": `format = 3` or higher gives "needs a newer version of
  Oxytide"; add every limit the first test below reports as missing.
- New chapter "Before you share a design": the smallest window (480 × 300),
  200 % interface size, a long title, the queue open, the detail view, no
  warnings in the picker, and the font files sent along.

**Tests**

- `the_documentation_states_every_limit`: a table of (chapter heading, number
  as written) built from the constants: `MAX_BYTES` "64 KB", `MAX_DEPTH`,
  `MAX_NARROW`, `MAX_CELLS`, `LARGE_TEXT`, `MAX_LARGE_SIZES`, the ends of `GAP`,
  `FONT_WEIGHT`, `RADIUS`, `BORDER`, `TEXT_SIZE`, `NAME_SIZE` and
  `PLAYHEAD_SHARES`, `MAX_TRACKS`, `MAX_NESTING`, `MAX_FILES`, the 40 letters
  of an id, 16 KB for a colour theme, 5 MB for a font. Asserts that the text
  between that heading and the next contains the number.
- `the_documentation_states_the_default_lists`: the default of `buttons`, of
  the `show` of `status` and of the `show` of `nav`, written as a TOML list
  from the reader's constants, each appears in "Elements".
- `sections_in_the_documentation_stand_alone`: every `toml` block whose first
  line is `[colors]`, `[fonts]`, `[shape]` or `[motion]` is read behind
  `format = 2` and `name = "x"`: no problem, no warning; at least one block of
  each of the four kinds is found.
- `the_examples_in_the_documentation_have_no_problems_and_no_warnings`
  (exists): its `[true, true, false]` grows if a complete example is added.

- [ ] Write the three tests. Run them. Expected: the limits test fails and
      names what `API.md` lacks; the other two may fail for a missing block.
- [ ] Make the edits above. Run the tests in `theme::read`. Expected: PASS.
- [ ] Run the suite and `nix flake check`. Commit. Pull request 1 has tasks 1
      and 2 and is opened when the maintainer has seen the pictures.

## Task 3: No choice is Flood

**Files:** `src/theme/files.rs`, `src/app/themes_ui.rs`,
`src/app/test_app.rs:118`, `src/app/way_out.rs`, and the tests named below.

**Interfaces**

```rust
// src/theme/files.rs
/// The id that `id` stands for: Flood where nothing is chosen.
pub fn chosen(id: &str) -> &str
// `choose` starts with `chosen(id)`. Its fallback stays `glass()`.

// src/app/themes_ui.rs
impl App {
    /// The theme in use, also where the settings name none.
    pub(crate) fn theme_id(&self) -> &str      // files::chosen(&self.cfg.theme)
}
```

- `themes_ui.rs` reads `cfg.theme` in lines 23, 24, 29, 35, 50, 62, 83, 119,
  122 and 145. All of them use `theme_id()`. The two writes (63, 104) stay.
- The picker shows Flood first, then Glass, then the files. Its help text:
  "The look of the whole app. Flood and Glass are built in and follow the
  cover; a theme file brings its own look (see API.md to make one)."
- `TestApp::new` sets `theme: GLASS.into()`, with one line saying that most
  tests are about Glass. Tests that mean the default clear the theme.
- These tests set the theme to `""` to get Glass back and now set `GLASS`:
  `pieces/opening.rs:824`, `pieces/mod.rs:1752`, `pieces/relief.rs:557`,
  `pieces/shrink.rs:950`, `pieces/detail.rs:529`, `pieces/waveforms.rs:444`,
  `pieces/own_colors.rs:137`, `theme_fonts.rs:351, 389, 808, 835, 963`.

A trial of this change failed 85 of 2005 tests with the test app left on no
choice, and 17 with it pinned to Glass: the twelve places above and five tests
of picker, copy and `choose`, which the list below covers.

**Tests**

- `files.rs`: `no_choice_an_unknown_one_and_glass_give_glass` becomes
  `no_choice_gives_flood_and_an_unknown_one_glass`: `choose("", &[])` is
  `flood()`, `choose("builtin:glass", ..)` and `choose("gone", ..)` are
  `glass()`, and a file that does not read is `glass()`.
- `themes_ui.rs`: `no_choice_and_glass_are_two_things` becomes
  `no_choice_is_flood_and_stays_no_choice`: with theme `""` the design is
  `flood()` after one frame, also while the folder has not answered;
  `cfg.theme` is still `""` after 3 s; a click on "Glass" gives
  `"builtin:glass"` and `glass()`; the round trip through JSON at its end stays.
- `a_copy_of_no_choice_is_a_copy_of_flood`: theme `""`, click *Copy this
  theme*; afterwards `cfg.theme == "flood-copy"` and the file starts like
  `flood.toml`.
- `a_broken_chosen_file_is_glass_not_the_default`: theme `"own"`, `own.toml`
  does not read: the design is `glass()`, the picker names the problem,
  `cfg.theme` stays `"own"`.
- `without_shaders_no_choice_is_glass`: theme `""`, painter `Failed`: the design
  is `glass()` and the picker says "The graphics driver cannot draw the flood,
  so Flood looks like Glass here."
- `way_out.rs`, `every_page_of_the_settings_and_the_picker_can_be_reached`:
  starts with theme `""`, clicks "Glass" and expects `GLASS`, then clicks
  "Flood" and expects `FLOOD`, in every window and font size it has.

- [ ] Write the tests above. Run them. Expected: FAIL (`chosen` is missing; no
      choice gives Glass).
- [ ] Add `chosen` and `theme_id`, change the picker and the test app.
- [ ] Run the suite. Expected: PASS, and `nothing_is_lost_in_flood` untouched.
- [ ] On the real system: start the debug build in demo mode with an empty
      throwaway config. The first frame is Flood, the picker lights "Flood",
      *Copy this theme* writes `flood-copy.toml`. Start it again on a driver
      that offers only OpenGL 2.1 (with Mesa: `MESA_GL_VERSION_OVERRIDE=2.1`):
      Glass, with the line in the picker.
- [ ] Commit.

## Task 4: The note about the new look

**Files:** `src/config.rs`, `src/app.rs` (toasts, `update`),
`src/app/themes_ui.rs`.

**Interfaces**

```rust
// src/config.rs, in Settings; `Default` sets it to true
/// Told once that Flood is the new look. A file from before the key says false.
#[serde(default)]
pub flood_noted: bool,

// src/app.rs
pub(crate) const NEW_LOOK: &str =
    "New look: Flood. The one from before, Glass, is in Settings → Appearance → Theme.";
const NOTE_LIFE: f32 = 12.0;
fn toast_life(message: &str) -> f32          // NOTE_LIFE for NEW_LOOK, else TOAST_LIFE

// src/app/themes_ui.rs
impl App {
    fn owes_new_look(&self) -> bool
    /// Puts the note up while it is owed and no other message is shown.
    pub(super) fn tell_new_look(&mut self)
}
```

- `owes_new_look`: `!cfg.flood_noted`, `cfg.theme` is empty, a user is signed
  in, the WinAMP look is off, `design` is `flood()`, the flood's painter says
  `State::Works`, and the window is not hidden.
- `update` calls `tell_new_look` after `follow_chosen_theme`.
- `status_toast` uses `toast_life` in every place it used `TOAST_LIFE`. Where
  it removes a message whose time is over and that message is `NEW_LOOK`, it
  sets `cfg.flood_noted` and calls `touch()`. A message that replaces the note
  sets nothing, so the note comes again when that one has gone.
- The toast breaks into lines where the window is narrower than its text.

**Tests**

- `config.rs`, `only_a_file_from_before_owes_the_note`: `{"volume": 0.5}` reads
  with `flood_noted == false`; `Settings::default()`, a default written and
  read again, and `load_from` of a missing file all say `true`.
- `an_updated_user_reads_the_note_once`: theme `""`, `flood_noted = false`,
  painter `Works`: after two frames the toast is `NEW_LOOK`; after 12.5 s it is
  gone and `flood_noted` is `true`; no toast in the next 20 s.
- `the_note_waits_behind_sign_in_and_winamp`: with no user, and with the WinAMP
  look on, 20 s pass without a toast and `flood_noted` stays `false`; once
  signed in, or with the look off, the note is there.
- `the_note_comes_back_after_another_message`: the note is up, `toast("Copied
  to x.toml")` replaces it; 4 s later the note is up again and `flood_noted` is
  still `false`.
- `no_note_where_glass_is_shown`: none with the painter `Failed`, with theme
  `"builtin:glass"`, with a colour theme, or with fresh settings.
- `the_note_fits_the_smallest_window`: at 480 × 300, and at 960 × 600 with
  `ui_scale = 2.0`, every line of the note lies inside the window and above the
  controls.

- [ ] Write the tests. Run them. Expected: FAIL (the field is missing).
- [ ] Add the field, `toast_life`, the two functions and the call.
- [ ] Run the suite. Expected: PASS.
- [ ] On the real system: write `{"theme": ""}` as `settings.json` into a
      throwaway config and start the demo. The note is there for 12 s; after a
      restart it is not, and the file says `"flood_noted": true`.
- [ ] Commit.

## Task 5: The settings of Glass

**Files:** `src/app/settings_view.rs` (Appearance page, lines 521 to 706).

- While at least one of the rows that depend on the design is hidden ("Cover
  backdrop", "Fluid gradient", the section "Cover", "Depth blur"), the page
  shows one dim line below the theme rows: "Backdrop, cover effects and depth
  blur are settings of Glass and of themes built like it. They are hidden here
  and stay as you set them."
- The help of "Match the interface to the cover" ends with "fall back to the
  theme's own colours." It said "the default look", which now reads as Flood.

**Tests** (beside the existing tests of the settings)

- `the_settings_say_where_the_rows_of_glass_are`: in Flood the Appearance page
  has the line and none of "Cover backdrop", "Reflection", "Depth blur"; in
  Glass it has the three rows and not the line.
- `the_settings_of_glass_outlast_flood`: set every value of those rows away
  from its default in Glass, pick Flood, draw, pick Glass: the settings written
  as JSON are the same as before, apart from `theme`.

- [ ] Write the tests. Run them. Expected: the first fails, the second passes
      (it pins what is true today).
- [ ] Add the line and change the help text. Run the suite. Commit.

## Task 6: README, pictures, `API.md` for the default

**Files:** `README.md`, `API.md`, `docs/screenshots/`, the spec (status line of
"Order of work" item 6).

**Pictures**, all 1440 × 900 JPEG, taken after task 5:

| File | Scene | Place and alt text |
|---|---|---|
| `flood.jpg` (new) | Default, no theme set; a playlist open, second song at 1:00 | First picture, 92 %. "Oxytide as it starts: a playlist and the lyrics on the dark colour of the cover, the title of the song in large letters, and the light colour flooding in from the left" |
| `flood-detail.jpg` (new) | Default, detail view at 1:00 | Strip, 32 %. "The full-screen player of Flood: the cover as a relief of blocks above the waveform of the song with the lyrics in it" |
| `flood-playlists.jpg` (kept) | | Moves into the strip, 32 %, alt text unchanged |
| `equalizer.jpg` (retaken) | Default, settings on the page `equalizer` | Strip, 32 %, alt text unchanged |
| `now-playing.jpg` (kept) | | Themes section, 48 %. Alt text gets "Glass: " in front |
| `cover-transition.jpg` (kept) | | Themes section, 48 %. Alt text gets "Glass: " in front |
| `board.jpg` (kept) | | Themes section, 48 % |
| `songbook.jpg` (new) | `OXYTIDE_SHOT_THEME=songbook`, playlist open at 1:00 | Themes section, 48 %. "Songbook, a theme file from the examples: light, with the lyrics beside the playlist" |
| `playlist.jpg` | | Removed; the first picture shows a playlist |

**README**

- "Looks" gets a first point: "**Flood:** the look Oxytide starts with. The
  window has two colours from the cover, and the light one floods in from the
  left as the song goes on. Glass, the look from before, is in *Settings →
  Appearance*."
- "Themes and API": "Two designs are built in: Glass, the look Oxytide starts
  with, and **Flood**, which shows …" becomes "Two designs are built in:
  **Flood**, the look Oxytide starts with, and Glass, the look it had before.
  Flood shows …". The rest of the paragraph stays.
- "`examples/themes/` has more themes" names them: Board, Sidecar, Songbook and
  Marquee as whole designs, and three colour themes.

**`API.md`**

- "keeps the arrangement of Glass, the built-in look" becomes "… of Glass, one
  of the two built-in looks".
- "Your first change": "If you have not picked a theme, the file is
  `flood-copy.toml`." Step 2 becomes: find `radius = 0` under `[shape]` and
  make it `radius = 12`; step 3: the buttons have round corners. One sentence
  keeps the Glass case (`glass-copy.toml`, `radius = 16`).
- New short chapter "Which look is shown" after "Where it goes": no theme
  picked gives Flood; without OpenGL 3.3 or OpenGL ES 3.0 Flood looks like
  Glass and the picker says so; a picked file that is gone or cannot be read
  gives Glass until it is right.

- [ ] Take the pictures and look at each one: no account, no toast, the text
      readable at the width it has in the README.
- [ ] Make the edits. `cargo test --locked -p oxytide -- documentation`.
      Expected: PASS.
- [ ] Mark item 6 of "Order of work" in the spec as built, with this plan.
- [ ] Run the suite and `nix flake check`. Commit. Pull request 2 has tasks 3 to
      6 and is opened when the maintainer has tried a build, once with settings
      from before the update.
