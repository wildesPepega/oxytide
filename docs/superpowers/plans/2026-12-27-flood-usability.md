# Flood usability: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: use
> superpowers:subagent-driven-development or superpowers:executing-plans to
> work through this plan task by task. Steps use checkboxes (`- [ ]`).

**Goal:** In Flood, seeking works from the whole lower part and a thin line
shows where; "Mixes" is an entry on the left; the big title becomes small
while a list is scrolled; a button opens the full-screen player; the drawer
with all the lyrics is called "Full lyrics".

**Architecture:** Three small additions to the theme format (`style` on
`seek`, `rows_scrolled` on a group, the words `"mixes"` and `"detail"`), each
read in `src/theme/` and drawn in `src/app/pieces/`. Nothing is drawn or
changed for a theme that does not use them. The glide of the rows replaces
the sizes of the drawing before it is arranged, so the one pipeline of
`draw_view` runs as before.

**Tech stack:** Rust, egui/eframe 0.31.1, the existing crates only.

**Spec:** `docs/superpowers/specs/2026-12-27-flood-usability-design.md`. It
adds to `docs/superpowers/specs/2026-12-23-design-themes-design.md`.

| Task | What | Commit |
|---|---|---|
| 1 | A drag that starts on a link seeks | `feat(player): seek by a drag that starts on a link` |
| 2 | The seek line | `feat(theme): a seek line across the window` |
| 3 | `rows_scrolled`: reading, checking, the two sizes | `feat(theme): read rows_scrolled` |
| 4 | The glide of the rows and of the text | `feat(flood): a title that makes room for a scrolled page` |
| 5 | Mixes | `feat(flood): a wall of mixes` |
| 6 | The button and "Full lyrics" | `feat(flood): a button for the full-screen player` |

Tasks 1 and 2 belong together, 3 and 4 too. 5 and 6 stand alone.

## Global Constraints

- No new crate, no new feature of an existing one.
- English in code, comments, tests, docs and commit messages.
- Conventional Commits, signed, one per task. The implementer never pushes.
- Commands run through `~/.cache/scratch/nd.sh <command>` in this worktree,
  with its own `CARGO_TARGET_DIR` and a timeout:
  `cargo test --workspace --locked`,
  `cargo check --package oxytide --no-default-features --locked`,
  `cargo clippy --workspace --all-targets --locked -- -D warnings`,
  and `nix flake check -L` after the last task.
- Every task is green by itself. What a later task uses first carries
  `#[cfg_attr(not(test), expect(dead_code, reason = "…"))]` until then.
- Implementers never use the user's account, `~/.config/oxytide` or a running
  Oxytide, and never contact TIDAL. Live runs use `OXYTIDE_DEMO=1` in a
  headless sway.
- Glass, Board, the colour themes and existing theme files look and behave as
  before. The one exception is Task 1. `glass_puts_everything_where_it_was`,
  `glass_has_no_warnings`, `glass_is_read_as_it_is_written` and the list
  `ENTRIES` in `drawer.rs` are the guard. They are not edited to make a task
  pass.
- Movement runs on time: `ui::glide_time` for a glide to a goal,
  `ui::frame_time` for what keeps running, `ui::repaint_in` for the next
  frame, never `request_repaint()`. Nothing asks for frames while the window
  rests, and nothing is animated while `Sight::Hidden`.
- Everything that can be clicked has an id made from its content
  (`ui.interact` with a named id, or `allocate_for`), never from its place in
  the frame.
- `f32::clamp` panics when the lower limit is above the upper one. Where a
  limit comes from the window, use `.max(a).min(b)` or check first.
- A fitted text above 100 points costs 4 to 19 ms when it is laid out in a new
  size. No task may lay one out in a size that changes from frame to frame.
- Comments: none by default. A comment stays only where the code beside it
  cannot say the reason.
- Each task updates the rows of `API.md` and of the older spec that it
  changes. They are named in the task.

## Decisions the spec left to the plan

1. **How a link is known (Task 1).** By place, not by id: the rects in which
   `title`, `artist` and `status` were drawn in the last frame. `artist_links`
   gives its labels automatic ids and is called from many places. Its
   signature stays. Price: for one frame after a change of layout the rects
   are old. A press in that frame behaves as it does today.
2. **Where the line's code lives (Task 2).** In a new file
   `src/app/pieces/seek_line.rs`. `player.rs` keeps the drag.
3. **★ The row of the line takes its height from the title (Task 2).**
   `rows = ["22vh", "24", "48"]` instead of adding 24 points to the lower
   part. Price: a title that is limited by height is about 12 % smaller.
4. **`rows_scrolled` is not added to `GRID_KEYS` (Task 3).** That list also
   reserves names of areas, and an existing file must not break. Price: the
   key is listed by hand in three places of the reader.
5. **★ During the glide every fitted text is scaled, not only the title
   (Task 4).** One rule instead of a special case. Texts whose room does not
   change get the scale 1.
6. **★ No "Refresh" in the wall of mixes (Task 5).** Home has one. The wall
   only offers "Try again" where loading failed.
7. **★ The button hides first (Task 6).** It is the last word of `buttons`,
   and rows hide from the end.

## Where this meets `feat/queue-level`

That branch is merged first. Rebase on it before Task 1 and read its diff.
Places both touch, by symbol:

| Symbol | What it does there | What this plan does there |
|---|---|---|
| `Want` in `src/app/pieces/mod.rs` | adds `Jump`, `Remove`, `ClearQueue` | `Wall` becomes `Wall(WallKind)` (Task 5) |
| `App::carry_out` | new arms for the queue; `Want::Queue` opens the level "Queue" in Flood | the two `Want::Wall` arms (Task 5) |
| `App::piece_controls`, arm `Button::Queue` | what lights the button and what it wants | a new arm `Button::Detail` right after it (Task 6) |
| `button_entry` and `more_entries` in `more.rs` | the entry "Queue" | the entry for `Button::Detail`, and `find_missing` (Task 6) |
| `FUNCTIONS` in the tests of `drawer.rs` | entries for the queue | the entry "the mixes" (Task 5) |
| tests in `timeline.rs`, `drawer.rs`, `own_colors.rs`, `detail.rs` that expect the tab "Text" | may add more | all become "Full lyrics" (Task 6). Search for `"Text"` again after the rebase. |
| `API.md`, the older spec | rows on the queue | rows named in each task |

`src/theme/flood.toml` is not changed by that branch.

## Review Focus

1. Press on the title, move 144 points, let go: the song moves 20 seconds and
   no album opens. → Task 1, `a_drag_that_starts_on_the_title_seeks`
2. Press on "Next", slip 144 points, let go: nothing. → Task 1,
   `a_slip_on_a_button_seeks_nothing`
3. Glass: a drag from its title does nothing. → Task 1,
   `glass_takes_no_drag`
4. Click on the line at x = 720 of 1440: the song is at half, the player does
   not open. → Task 2, `a_click_on_the_line_jumps`
5. The handle is on the front, also with waves. → Task 2,
   `the_handle_sits_where_the_front_crosses_the_line`
6. A resting window asks for no frames, with the line and after a glide.
   → Task 2 `the_line_asks_for_no_frames`, Task 4
   `the_window_rests_after_the_glide`
7. A custom theme with an area called `rows_scrolled` is still read.
   → Task 3, `an_area_may_have_the_name_of_the_key`
8. While the rows glide, no text is laid out. → Task 4,
   `no_size_is_laid_out_while_the_rows_glide`
9. The row under the pointer does not move during the glide. → Task 4,
   `the_list_holds_still_while_the_title_glides`
10. A list that would fit under the small title keeps the large one.
    → Task 4, `a_short_list_keeps_the_large_title`
11. A text `nav` without `show` has five entries. → Task 5,
    `a_text_nav_without_show_has_no_mixes`
12. The settings menu of Glass has no "Mixes", its "…" menu no new entry.
    → Task 5 `glass_and_board_have_no_mixes_entry`, Task 6
    `a_theme_without_the_button_gets_no_entry`

## Files

| File | Tasks | What |
|---|---|---|
| `src/app/pieces/player.rs` | 1, 2, 6 | `drag_seek`, `Grab`, the arm `Button::Detail` |
| `src/app/pieces/mod.rs` | 1, 2, 4, 5 | `draw_view`, `draw_piece`, `measure`, `click_area`, `Want`, `carry_out`, `piece_content` |
| `src/app/pieces/seek_line.rs` | 2 | new |
| `src/app/pieces/flooded.rs` | 2 | `front_at` |
| `src/flood.rs` | 2 | `edge_at` becomes `pub` |
| `src/theme/parts.rs` | 2, 5, 6 | `SeekStyle`, `Options::Seek`, `NavPart::Mixes`, `Button::Detail` |
| `src/theme/reader.rs`, `src/theme/read.rs` | 3 | the key, its checks |
| `src/theme/layout.rs` | 3 | `Drawing::rows_scrolled` and four methods |
| `src/app/pieces/shrink.rs` | 4 | new |
| `src/app/pieces/large_text.rs` | 4 | tests, and whatever drawing a scaled text needs |
| `src/app/pieces/wall.rs`, `text_nav.rs`, `more.rs` | 5, 6 | the kind of wall, the entry, `Missing` |
| `src/app.rs`, `src/net.rs` | 5 | `HomeLoad`, `Ev::HomeFailed`, the settings menu |
| `src/app/pieces/detail.rs` | 6 | `tab_labels` |
| `src/theme/flood.toml` | 2, 4, 5, 6 | |
| `API.md`, `docs/superpowers/specs/2026-12-23-design-themes-design.md` | all | |

---

### Task 1: A drag that starts on a link seeks

**Files:** `src/app/pieces/player.rs`, `src/app/pieces/mod.rs`, `API.md`, the
older spec.

**Interfaces:**

```rust
// src/app/pieces/mod.rs, fields of App
/// Where `title`, `artist` and `status` were drawn: in the last frame, and so far in this one.
song_links: Vec<Rect>,
song_links_now: Vec<Rect>,

// src/app/pieces/player.rs
/// Whether a press starts a seek in `area`. `click` and `drag` are egui's hits of this frame.
fn starts_seek(click: Option<&egui::WidgetRect>, drag: Option<&egui::WidgetRect>, area: egui::Id, links: &[Rect]) -> bool
```

- `draw_view` moves `song_links_now` into `song_links` and empties it before
  anything is drawn. `draw_piece` pushes `cell` for `Element::Title`,
  `Element::Artist` and `Element::Status`.
- `starts_seek` is true when `drag` is the area and `click` is the area or a
  widget whose rect lies inside one of `links`. With either hit missing it is
  false, as today.
- `drag_seek` uses it in place of `hits_nothing_else`. The comment above the
  old closure goes with it. Nothing else in `drag_seek` changes.

**Docs:** `API.md`, "Keys for every element and group": the sentence "Buttons
and links always win over `click` and `drag`" becomes: buttons always win; a
link wins the click, and a drag that starts on the title, an artist or the
note of a jam seeks. The older spec, "What a click does": the same.

- [ ] **Tests** in `player.rs`, with the helpers that are there (`seeking()`,
  `dragged`, `after_drag`, `TENTH = 144.0`, which is 20 seconds):
  - `a_press_starts_a_seek_on_the_area_and_on_links_only` (unit test of
    `starts_seek`): area and area → true; click on a widget inside a link
    rect, drag on the area → true; click on a widget outside every link rect,
    drag on the area → false; drag on another widget → false; either `None`
    → false.
  - `a_drag_that_starts_on_the_title_seeks`: Flood at 1440 × 900, press in the
    middle of the title "Song 2", move `TENTH` to the right, let go. The song
    is asked to seek once, 20.0 seconds after where it was. `view` and
    `open_album` are what they were.
  - `a_click_on_the_title_still_opens_the_album`: press and let go at the same
    place. No seek. The album is asked for.
  - `a_right_click_on_the_title_still_opens_its_menu`: the menu of the song is
    open. A move of `TENTH` with the right button held seeks nothing.
  - `a_drag_that_starts_on_an_artist_seeks` and
    `a_drag_that_starts_on_the_jam_note_seeks`: as the first, and no artist
    page and no jam opens.
  - `a_slip_on_a_button_seeks_nothing`: press on the play button, move
    `TENTH`, let go. No seek, `playing` unchanged.
  - `a_drag_on_the_volume_changes_the_volume_only`: no seek, the volume
    differs.
  - `board_seeks_from_its_title_too`: `examples/themes/board.toml`, same
    assertion as the first test.
  - `glass_takes_no_drag`: Glass, a drag of `TENTH` from its title. No seek.
- [ ] Run them, see them fail.
- [ ] Implement.
- [ ] Run everything. Commit:
  `feat(player): seek by a drag that starts on a link`

---

### Task 2: The seek line

**Files:** `src/theme/parts.rs`, `src/app/pieces/seek_line.rs` (new),
`src/app/pieces/mod.rs`, `src/app/pieces/player.rs`,
`src/app/pieces/flooded.rs`, `src/flood.rs`, `src/theme/flood.toml`,
`API.md`, the older spec.

**Interfaces:**

```rust
// src/theme/parts.rs
words!(SeekStyle { Bar = "bar", Line = "line" });
// in Options:
Seek { style: SeekStyle },
// Element::own_keys: Element::Seek => &["style"]

// src/flood.rs
pub fn edge_at(edge: &Edge, screen: Rect, y: f32) -> f32   // was private

// src/app/pieces/flooded.rs
/// Where the front of this frame crosses the height `y`. `None` without a flood.
pub(super) fn front_at(&self, screen: Rect, y: f32) -> Option<f32>

// src/app/pieces/player.rs
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Grab {
    /// The song moves from where it is.
    Along,
    /// The song goes to the place under the pointer.
    Here,
}
pub(super) fn drag_seek(&mut self, ui: &egui::Ui, area: &egui::Response, grab: Grab)

// src/app/pieces/seek_line.rs
pub(super) const ROOM: f32 = 24.0;
const LINE_BELOW_TOP: f32 = 7.0;
const THIN: f32 = 1.0;
const PLAYED: f32 = 2.0;
const HANDLE: f32 = 5.0;
const HELD: f32 = 7.0;
const TICK: f32 = 9.0;
const TIME: f32 = 11.0;
const EDGE: f32 = 8.0;
const REST: f32 = 0.35;

/// What the line shows in this frame.
#[derive(Clone, PartialEq, Debug, Default)]
pub(super) struct Line {
    /// Where the line is, across the window.
    pub y: f32,
    pub played_to: Option<f32>,
    /// Centre and radius.
    pub handle: Option<(Pos2, f32)>,
    /// The x of the tick, the left edge of its time and the time.
    pub mark: Option<(f32, f32, String)>,
}

impl App {
    pub(super) fn piece_seek_line(&mut self, ui: &mut Ui, name: &str, cell: Rect)
    fn line(&self, ui: &Ui, band: Rect, is_near: bool) -> Option<Line>   // None without a song
}

// fields of App
/// The area of this frame that says `drag = "seek"` itself.
seek_area: Option<Rect>,
#[cfg(test)] pub(super) seek_line: Option<Line>,
```

- `Reader::options` reads `style` for `Element::Seek` with `self.word`. The
  default is `SeekStyle::Bar`. A wrong word gives
  `"lines" is not a value of "style", use "bar" or "line"`.
- `measure`: a `seek` with `SeekStyle::Line` is `vec2(inner.x, ROOM)`.
  `draw_piece` calls `piece_seek_line` for it and `piece_seek` otherwise.
- `click_area` sets `seek_area = Some(rect)` when `style.drag ==
  Some(Drag::Seek)`, and calls `drag_seek(ui, &resp, Grab::Along)`.
  `draw_view` clears `seek_area` at its start.
- `drag_seek` with `Grab::Here`: when the drag starts, `from` is the time of
  the place where the button went down, `(x − screen.left) / screen.width ×
  duration`. With `Grab::Along` it is `self.position`, as today.
- `piece_seek_line`:
  - `band` is `cell` with the x range of `ui.ctx().screen_rect()`. It paints
    with a painter whose clip is the band, not the cell.
  - Only when `can_seek()`: `ui.interact(band, Id::new(("seek line", name)),
    …)` senses clicks and drags and is not focusable. A click with a pointer
    place sets `scrub` to the time of that place and goes through
    `seek_to_scrub`. Then `drag_seek(ui, &resp, Grab::Here)`.
  - `is_near` is `scrubbing`, or the pointer is in the band, or in
    `seek_area`. Use `ui.rect_contains_pointer`, so a menu above hides it.
  - Cursor: `CursorIcon::ResizeHorizontal` over the band and while
    `scrubbing`. It is set here and not in `drag_seek`, so views without a
    line keep their cursors.
  - It asks for no frame.
- `line`: `played_to` is `front_at(screen, y)`, or without a flood
  `shown_position() / duration` of the width. It is `None` when
  `!can_seek()`. `handle` is at `(played_to, y)` with `HANDLE`, or `HELD`
  while `scrubbing`, and only when `is_near`. `mark` is there when `is_near`
  and not `scrubbing` and the pointer has a place. Its time is
  `format_duration` of the place. Its left edge keeps the text between
  `EDGE` and `width − EDGE`.

**`flood.toml`:** `[main.foot]` gets `rows = ["22vh", "24", "48"]` and the row
`seek seek seek seek` between the two rows of its layout. New section
`[main.seek]` with `style = "line"`.

**Docs:** `API.md`: the row of `seek` in the table of elements, the table of
options (`seek.style`), a paragraph on the line in "The flood". The older
spec: the row of `seek` in "Elements", and Flood's lower part in "Main view:
Flood".

- [ ] **Tests.** In `read.rs`:
  - `a_seek_takes_a_style`: no `style` → `Options::Seek { style:
    SeekStyle::Bar }`; `style = "line"` → `SeekStyle::Line`; `style =
    "lines"` → refused with
    `"lines" is not a value of "style", use "bar" or "line"` and the line of
    the value.
  - `flood_has_a_line_in_every_drawing`: `seek` is in the wide drawing and in
    both narrow ones.
- [ ] **Tests** in `seek_line.rs`. Flood at 1440 × 900, a song of 200
  seconds, Motion on Calm unless said. `y` is `place(&test, "seek").top() +
  7.0`.
  - `the_row_of_the_line_is_24_high`: `place(&test, "seek").height() == 24.0`,
    `place(&test, "title").height() == 198.0`, and the lower edge of
    `content` is 3.0 lower than on main (the lower part is 270 high, it was
    273).
  - `a_click_on_the_line_jumps`: click at `(720, y)`. One seek, to 100.0.
    `now_open` is false.
  - `the_line_runs_across_the_whole_window`: click at `(18, y)`, which is left
    of the lower part. One seek, to 2.5.
  - `a_click_beside_the_line_still_opens_the_player`: click at
    `(700, 860)`. No seek, `now_open` is true.
  - `a_drag_on_the_line_follows_the_pointer`: press at `(360, y)`, move to
    `(720, y)`. `scrub == 100.0` while held, one seek to 100.0 when let go.
  - `a_drag_beside_the_line_moves_from_where_the_song_is`: the song at 50.0,
    press at `(700, 860)`, move `TENTH`. One seek, to 70.0.
  - `the_handle_shows_with_the_pointer_in_the_lower_part`: pointer at
    `(700, 300)` → `handle == None`, `mark == None`, `played_to ==
    Some(360.0)` with the song at 50.0. Pointer at `(1080, 700)`, in the
    row of the title → `handle == Some((pos2(360.0, y), 5.0))` and the mark is at x =
    1080.0 with the time `"2:30"`.
  - `the_handle_is_larger_while_dragging_and_the_mark_is_gone`: radius 7.0,
    `mark == None`.
  - `the_handle_sits_where_the_front_crosses_the_line`: Motion on Full, music
    with a pulse, 30 frames. In each, `handle.x == front_at(screen, y)`.
    With Calm it is `self.front`.
  - `the_time_stays_inside_the_window`: pointer at `(2, y)` → the left edge of
    the time is 8.0. Pointer at `(1438, y)` → its right edge is at most
    1432.0.
  - `without_a_song_there_is_no_line`: `seek_line == None`, a click at
    `(720, y)` does nothing.
  - `a_song_without_a_length_has_a_bare_line`: `duration = 0.0` → `played_to`,
    `handle` and `mark` are `None`, a click seeks nothing.
  - `the_pointer_is_an_arrow_to_both_sides_on_the_line`: over the band
    `ResizeHorizontal`, at `(700, 860)` `PointingHand`.
  - `the_line_asks_for_no_frames`: paused, the pointer outside the window.
    After the window has come to rest, a frame asks for no other. Measure it
    the way the tests of `step_wall` do.
  - `a_line_outside_a_flood_ends_at_the_place_in_the_song`: a theme made with
    `themed(...)` without a flood and with `[main.seek] style = "line"`, the
    song at 50.0 → `played_to == Some(360.0)`.
- [ ] Run them, see them fail.
- [ ] Implement.
- [ ] Run everything. `glass_puts_everything_where_it_was` stays green
  untouched. Commit: `feat(theme): a seek line across the window`

---

### Task 3: `rows_scrolled`: reading, checking, the two sizes

**Files:** `src/theme/layout.rs`, `src/theme/read.rs`, `src/theme/reader.rs`,
`API.md`, the older spec.

**Interfaces:**

```rust
// src/theme/layout.rs
pub struct Drawing {
    // …
    /// The rows while the page is scrolled. Only a group has them.
    pub rows_scrolled: Option<Vec<Size>>,
}

impl Size {
    /// Whether the size depends on the window alone: points, vw, vh, or a clamp of these.
    pub fn is_of_window(&self) -> bool
}

impl Drawing {
    /// Whether it or a group in it has `rows_scrolled`.
    pub fn shrinks(&self) -> bool
    /// With `rows_scrolled` in place of `rows`, in every group. For the checks of the reader.
    pub fn fully_scrolled(&self) -> Drawing
    /// With every changed row `share` of the way to its scrolled size, in points.
    pub fn scrolled(&self, share: f32, window: Vec2) -> Drawing
    /// The height that all groups give up when they are fully scrolled.
    pub fn gives_up(&self, window: Vec2) -> f32
}

// src/theme/reader.rs
pub const SCROLLED_KEY: &str = "rows_scrolled";
```

- About 16 places build a `Drawing { … }`, most of them in tests. They get
  `rows_scrolled: None`.
- A row gives up `(rest − scrolled).max(0.0)`, both from `Size::fixed` at the
  window. `scrolled` writes `Size::Fixed(Length::Points(rest − share ×
  given_up))` for rows whose two sizes differ, and leaves the others as they
  are. Groups in groups add up.
- The reader, in `Reader::what` for a group: the allowed keys are
  `GRID_KEYS`, `STYLE_KEYS` and `SCROLLED_KEY`. `Reader::drawing` reads the
  key when `depth > 0`. `SCROLLED_KEY` is not in `GRID_KEYS` and not among
  the reserved names.
- `Reader::check_key` adds `SCROLLED_KEY` to `elsewhere`, so `[main]`,
  `[[main.narrow]]` and the section of an element say
  `"rows_scrolled" does nothing in [main]`. A group of `[detail]` reads it,
  warns with the same words, and drops it.
- Errors, each at the place named:
  - at the key: `"rows_scrolled" has 2 entries, "rows" has 3`
  - at the key: `"rows_scrolled" needs "rows" in the same section`
  - at the entry: `"rows_scrolled" changes row 1, which needs a size in
    points, "vw" or "vh" in both lists`. Rows count from 1. A row whose two
    entries are the same text is not changed and may be anything.
- `Reader::view` and `Reader::narrow`: where a drawing `shrinks()`,
  `check_required` runs again on `fully_scrolled()`. A problem that only this
  run finds has the same text and is placed at the entry of `rows_scrolled`.
  `check_room` learns which key to blame.
- `check_large_text` does not change.

Nothing calls `scrolled` and `gives_up` before Task 4.

**Docs:** `API.md`: `rows_scrolled` in the keys of a group, with the rules,
the note that the group should lie below the page, and the two lists
"Refused" and "Only a warning". The older spec: "The drawing".

- [ ] **Tests** in `layout.rs`:
  - `rows_glide_between_their_two_sizes`: a group with `rows = ["22vh", "24",
    "48"]` and `rows_scrolled = ["6vh", "24", "48"]`, window 1440 × 900.
    `scrolled(0.0, …)` has the rows 198.0 points, `"24"`, `"48"`;
    `scrolled(0.5, …)` 126.0; `scrolled(1.0, …)` 54.0. `gives_up == 144.0`.
    At 860 × 640 `gives_up` is 102.4 within 0.01.
  - `a_row_never_grows`: `rows = ["10vh"]`, `rows_scrolled = ["200"]` at a
    height of 900 → `scrolled(1.0, …)` has 90.0, `gives_up == 0.0`.
  - `groups_in_groups_add_up`: 144.0 outside and 20.0 inside → 164.0.
  - `a_drawing_without_the_key_does_not_shrink`: `shrinks()` is false for
    every drawing of Glass and of `examples/themes/board.toml`, and
    `scrolled(1.0, …)` equals the drawing.
- [ ] **Tests** in `read.rs`, with `small(...)`, `refused(...)` and
  `warnings(...)`:
  - `a_group_takes_rows_scrolled`: read as `Some` with three sizes.
  - `rows_scrolled_needs_as_many_entries_as_rows`,
    `rows_scrolled_needs_rows`,
    `rows_scrolled_changes_only_rows_of_the_window` (`"1fr"` → `"6vh"`,
    `"25vh"` → `"auto"` and `"25vh"` → `"10%"` are refused; `"1fr"` → `"1fr"`
    and `"25vh"` → `"clamp(40, 6vh, 80)"` are read): the exact texts above,
    and the line.
  - `rows_scrolled_does_nothing_outside_a_group_of_main`: in `[main]`, in
    `[[main.narrow]]`, in `[main.title]` and in `[detail.foot]` one warning
    each, `"rows_scrolled" does nothing in <section>`, and the design is
    accepted.
  - `the_play_button_needs_room_in_the_scrolled_rows_too`: a group with
    `controls` in a row of `"60"` that becomes `"20"` → refused with
    `"controls" is in a row of at most 20 points, it needs` and the line of
    `rows_scrolled`.
  - `an_area_may_have_the_name_of_the_key`: a theme with a group
    `[main.rows_scrolled]` in its layout is accepted without a warning.
- [ ] Run them, see them fail.
- [ ] Implement.
- [ ] Run everything. Commit: `feat(theme): read rows_scrolled`

---

### Task 4: The glide of the rows and of the text

**Files:** `src/app/pieces/shrink.rs` (new), `src/app/pieces/mod.rs`,
`src/app/pieces/wall.rs`, `src/app/pieces/large_text.rs`,
`src/app/pieces/player.rs`, `src/theme/flood.toml`, `API.md`, the older spec.

**Interfaces:**

```rust
// src/app/pieces/shrink.rs
pub(super) const DOWN: f32 = 24.0;
pub(super) const UP: f32 = 1.0;
pub(super) const SECONDS: f32 = 0.25;

/// How far the scroll area in front is scrolled, and how far it can be.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Scrolled {
    pub offset: f32,
    pub most: f32,
}

#[derive(Default)]
pub(super) struct Shrink {
    is_small: bool,
    /// 0 at rest, 1 fully scrolled, before easing.
    t: f32,
    /// What the last frame reported.
    seen: Option<Scrolled>,
    /// The rooms of the fitted texts at rest, by name. Filled only while the rows glide.
    pub at_rest: BTreeMap<String, Vec2>,
}

impl Shrink {
    pub(super) fn report(&mut self, scrolled: Scrolled)
    /// Whether the rows should be small. `share` is how far they are now, eased.
    fn wants_small(is_small: bool, seen: Option<Scrolled>, gives_up: f32, share: f32) -> bool
    /// The share of this frame, eased. Asks for the next frame while it moves.
    pub(super) fn step(&mut self, ctx: &egui::Context, gives_up: f32, is_hidden: bool) -> f32
    /// By how much a fitted text is scaled in the room `now`.
    pub(super) fn scale(now: Vec2, at_rest: Vec2) -> f32
}

// field of App
shrink: Shrink,
```

- `wants_small`: without a report, false. When small: `offset >= UP`. When
  large: `offset > DOWN && most − gives_up × (1.0 − share) >= DOWN`.
- `step` takes `seen` (so a frame without a report counts as "not scrolled"),
  moves `t` toward 0 or 1 by `ui::glide_time(ctx) / SECONDS`, and returns the
  smoothstep of `t`. While `t` is not at its goal it calls
  `ui::repaint_in(ctx, Duration::ZERO)`. With `is_hidden` it sets `t` to the
  goal.
- `scale` is `(now.x / at_rest.x).min(now.y / at_rest.y).min(1.0)`, and 1.0
  where a side of `at_rest` is 0.
- `draw_view`, right after it has chosen the drawing: if it `shrinks()`,
  `share = self.shrink.step(ctx, drawing.gives_up(window), hidden)`, and for
  `share > 0.0` the rest of `draw_view` works on `drawing.scrolled(share,
  window)`. For a drawing that does not shrink nothing is called and nothing
  is copied.
- While `0.0 < share < 1.0`: arrange the drawing at rest once more with
  `App::arranged`, put the rooms of its fitted texts into `shrink.at_rest`,
  and give `fit_texts` those rooms in place of the ones of this frame.
  `draw_piece` draws a fitted text scaled by `Shrink::scale(room now, room at
  rest)`, aligned in its room as the unscaled text would be. Its click rect
  is the scaled one. egui 0.31.1 offers `Ui::with_visual_transform` and
  `Shape::transform`, and both scale text. Otherwise `at_rest` is empty and
  everything is as today.
- `piece_content` reports after `area.show`: `offset = shown.state.offset.y`,
  `most = (shown.content_size.y − shown.inner_rect.height()).max(0.0)`, but
  not while `wall.is_open`. `wall_tiles` reports the same from its scroll
  area. Nothing else reports.

**`flood.toml`:** `[main.foot]` gets `rows_scrolled = ["6vh", "24", "48"]`.

**Docs:** `API.md`: what counts as scrolled, the two thresholds, the rule for
short lists, the glide, in the paragraph on `rows_scrolled` from Task 3 and in
"Large text". The older spec: "Main view: Flood" and "Motion and CPU".

- [ ] **Tests** in `shrink.rs`, pure:
  - `it_turns_small_past_24_and_large_below_1`, with `most = 1000.0` and
    `gives_up = 144.0`: large and offset 24.0 → false; 24.5 → true; small and
    offset 1.0 → true; 0.5 → false; small and 10.0 → true; large and 10.0 →
    false.
  - `a_short_list_keeps_the_large_title`: large, offset 100.0, `gives_up =
    144.0`, share 0.0: `most = 167.0` → false, `most = 168.0` → true. With
    share 0.5 and `most = 96.0` → true (96 − 72 = 24).
  - `no_report_means_large`: `None` → false, also when small.
  - `a_text_is_scaled_to_the_smaller_side`: `scale(vec2(700, 54), vec2(1400,
    198)) == 54.0 / 198.0`; `scale(vec2(1400, 300), vec2(1400, 198)) == 1.0`;
    `scale(vec2(10, 10), Vec2::ZERO) == 1.0`.
- [ ] **Tests** in `mod.rs` or `shrink.rs`. Flood at 1440 × 900, a playlist of
  40 songs open, frames of 1/60 second:
  - `the_title_shrinks_when_a_list_is_scrolled`: at rest the title row is
    198.0 high. After the wheel has moved the list by 100 points and one
    second has passed, it is 54.0. The top of `content` is the same and its
    lower edge is 144.0 lower. `large_text.fitted_size("title")` is smaller
    than before. Back at the top and one second later it is 198.0, and the
    fitted size is the first one.
  - `the_glide_takes_time_not_frames`: with frames of 1/60 the title row is
    126.0 high within 0.5 after 0.125 seconds and 54.0 after 0.25 seconds.
    With frames of 1/30 the same heights at the same times.
  - `the_list_holds_still_while_the_title_glides`: the text "Song 5" has the
    same y in every frame from the scroll to the end of the glide, and the
    offset of the scroll area does not change.
  - `the_last_row_follows_the_edge_at_the_end_of_a_list`: scrolled to the end
    while large. During the glide the last row ends at the lower edge of
    `content` in every frame.
  - `a_list_that_would_fit_keeps_the_large_title`: so many songs that the
    list can be scrolled by 100 points → after a scroll of 60 the title row
    is still 198.0.
  - `between_the_thresholds_nothing_changes`: scrolled by 10 → 198.0. Small,
    then back to an offset of 10 → 54.0.
  - `a_glide_that_turns_around_continues_from_where_it_is`: at 0.125 seconds
    back to the top → the next frame is higher than 126.0 by less than 20.
  - `calm_glides_too`: Motion on Calm, 126.0 at 0.125 seconds.
  - `a_hidden_window_jumps`: with `Sight::Hidden` the first frame after the
    scroll has 54.0.
  - `the_window_rests_after_the_glide`: after the glide a frame asks for no
    other. Measured as in Task 2.
  - `home_and_the_wall_shrink_too`: Home scrolled by 100 → 54.0. With the
    wall open over a page at its top, 60 playlists, the tiles scrolled by
    100 → 54.0. With the wall open over a scrolled page and its tiles at the
    top → 198.0.
  - `a_new_page_starts_large`: small, then another playlist is opened → one
    second later 198.0.
  - `the_small_title_keeps_its_click_and_its_drag`: click → the album is
    asked for. A drag of `TENTH` → one seek, 20.0 later.
  - `glass_and_board_never_shrink`: scrolled by 100 in each, every placed
    rect is what it was before the scroll, apart from what is inside the
    page.
  - `narrow_flood_shrinks_by_its_own_measure`: at 860 × 640 the title row
    goes from 140.8 to 38.4.
- [ ] **Tests** in `large_text.rs`, where `TRIED` can be read:
  - `no_size_is_laid_out_while_the_rows_glide`: on the way down, `TRIED` is
    empty in every frame with `0 < share < 1`. On the way up it may have
    entries in the first of these frames only.
  - `a_second_round_trip_empties_no_texture`: down, up, then down and up
    again. During the second, the font texture is the same one in every
    frame. Compare as `running_over_the_wall_draws_few_sizes` does.
  - `the_scaled_title_ends_within_one_step_of_the_fitted_one`: the height of
    the title's letters in the last scaled frame and in the first fitted one
    differ by less than what 4 points of size make.
- [ ] Run them, see them fail.
- [ ] Implement.
- [ ] Run everything. Then one live run with `OXYTIDE_DEMO=1` in a headless
  sway: scroll a list down and up, take pictures at rest, in the middle and at
  the end, and look at them. Commit:
  `feat(flood): a title that makes room for a scrolled page`

---

### Task 5: Mixes

**Files:** `src/theme/parts.rs`, `src/app/pieces/text_nav.rs`,
`src/app/pieces/wall.rs`, `src/app/pieces/mod.rs`, `src/app/pieces/more.rs`,
`src/app/pieces/drawer.rs` (tests), `src/app.rs`, `src/net.rs`,
`src/theme/flood.toml`, `API.md`, the older spec.

**Interfaces:**

```rust
// src/theme/parts.rs
// NavPart gets Mixes = "mixes", after Playlists.
/// What a text `nav` shows when its section has no `show`.
pub const DEFAULT_SHOW: [NavPart; 5] = [NavPart::Home, NavPart::Search, NavPart::Playlists, NavPart::Settings, NavPart::Library];

// src/app/pieces/wall.rs
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub(in crate::app) enum WallKind {
    #[default]
    Playlists,
    Mixes,
}
// Wall gets: pub kind: WallKind
pub(in crate::app) fn open_wall(&mut self, kind: WallKind)

// src/app/pieces/mod.rs
// Want::Wall becomes Want::Wall(WallKind)

// src/app.rs
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum HomeLoad {
    #[default]
    Waiting,
    Done,
    Failed,
}
// field of App: home_load: HomeLoad
/// The mixes of Home, in its order, each once.
fn mixes(&self) -> Vec<&Playlist>
fn is_mix_section(playlists: &[Playlist]) -> bool   // the first uuid starts with "mix:"

// src/net.rs
// Ev gets HomeFailed

// src/app/pieces/more.rs
// Missing gets: pub mixes: bool
```

- `Reader::options` for `Element::Nav`: without `show` the list is
  `DEFAULT_SHOW`, not all of `NavPart::WORDS`.
- `piece_text_nav`: `NavPart::Mixes` draws `entry(ui, "Mixes", …)` and pushes
  `Want::Wall(WallKind::Mixes)`. "Playlists" pushes
  `Want::Wall(WallKind::Playlists)`. An entry is heavy when the wall is open
  with its kind. `room_for` counts the new row.
- `carry_out`: `Want::Wall(kind)` closes the wall when it is open with that
  kind. Otherwise `open_wall(kind)`. On an open wall `open_wall` changes
  `kind` only: `t`, `fades` and the flow stay. What is aimed at and focused
  is forgotten.
- `open_wall()` in the settings menu of `app.rs` becomes
  `open_wall(WallKind::Playlists)`.
- `wall_head`: the title is "Playlists" or "Mixes". For `Mixes` the only
  `HeadButton` is `Close`.
- `wall_tiles`: for `Mixes` the list is `self.mixes()`. The salt of the
  scroll area becomes `("tiles", kind, only_downloads)`, so each wall keeps
  its place. The ids of the tiles are made as today.
- `wall_note` for `Mixes`, only when `mixes()` is empty: `Waiting` →
  "Loading mixes…" with the spinner; `Failed` and `offline` → "Mixes need a
  connection."; `Failed` → "The mixes could not be loaded." and a button "Try
  again", which sets `Waiting` and sends `Cmd::LoadHome` once; `Done` → "No
  mixes yet. TIDAL makes them from what you listen to."
- `load_home` in `net.rs` sends `Ev::HomeFailed` where it only logged.
  `Ev::Home` sets `Done`, `Ev::HomeFailed` sets `Failed`, signing out sets
  `Waiting`. `playlists_view` uses `is_mix_section` for its own split.
- `find_missing`: `mixes` is true when some drawing of the design's main view
  has a `nav` that `leads_to(NavPart::Mixes)`, and the shown drawing has none
  or the settings menu already offers "Playlists" for another reason
  (`missing.nav || missing.is_home_covered`). The settings menu in `app.rs`
  draws `menu_item(ui, icons::STACK, "Mixes")` below "Playlists" when
  `missing.mixes`, and opens `WallKind::Mixes`.

**`flood.toml`:** `[main.nav]` gets
`show = ["home", "search", "playlists", "mixes", "settings", "library"]`.

**Docs:** `API.md`: `nav.show` in the table of options (the new word, and
that a `nav` without `show` has the five), "What a design leaves out". The
older spec: "The wall of covers", "Functions without a place".

- [ ] **Tests** in `read.rs`:
  - `a_text_nav_without_show_has_no_mixes`: equals `DEFAULT_SHOW`.
  - `mixes_is_a_word_of_show`: read, and a wrong word lists `"mixes"` among
    the choices. The existing tests that compare with `NavPart::WORDS` now
    compare with `DEFAULT_SHOW`.
- [ ] **Tests** in `text_nav.rs` and `wall.rs`, Flood at 1440 × 900 with the
  demo's Home ("Made for you" with "Daily Mix 1" to "Daily Mix 5"):
  - `mixes_stands_below_playlists`: `entry(test, "Mixes").top() ==
    entry(test, "Playlists").top() + 36.0`, and "Settings" is 36.0 lower than
    on main.
  - `the_wall_of_mixes_shows_the_mixes`: after `choose(test, "Mixes")` and
    one second: the heading is "Mixes"; "Daily Mix 1" to "Daily Mix 5" are
    drawn in the wall, once each; "Evening" and the playlists of "Popular
    playlists" are not; the head has "Close" and none of "New playlist",
    "Import", "Downloaded only".
  - `only_the_open_wall_is_heavier_in_the_nav`: replaces
    `only_playlists_is_heavier_in_the_nav_while_the_wall_is_open`. Both
    kinds are checked, each against all other entries.
  - `the_other_entry_changes_the_wall_without_closing_it`: the wall is open
    with playlists and `t == 1.0`. `choose(test, "Mixes")` → `is_open`,
    `t == 1.0`, `kind == Mixes`. Again "Mixes" → the wall closes.
  - `each_wall_keeps_its_scroll`: 60 playlists scrolled by 300, to "Mixes"
    and back → the offset is 300.
  - `a_mix_opens_from_the_wall`: a click on "Daily Mix 2" →
    `open_playlist` has the uuid `mix:demo2`, and the wall does what it does
    after a click on a playlist.
  - `the_wall_of_mixes_says_why_it_is_empty`: with `home` empty, the four
    states give the four texts, and only `Failed` while online has "Try
    again".
  - `try_again_asks_once`: one `Cmd::LoadHome`, `home_load == Waiting`.
  - `known_mixes_are_shown_whatever_the_state`: `home_load = Failed`,
    `offline = true`, Home filled → five tiles, no note.
- [ ] **Tests** in `drawer.rs` and `net.rs`:
  - `FUNCTIONS` gets `("the mixes", …)`: reached through the nav, or through
    `settings_menu(test, "Mixes")`, and true when the wall is open with
    `Mixes` and "Daily Mix 1" is drawn. The existing test that walks through
    `FUNCTIONS` in Flood at every width covers the narrow drawings.
  - `glass_and_board_have_no_mixes_entry`: the settings menus of Glass and
    Board at 1440, 899, 640 and 480 points of width contain no "Mixes".
  - `a_failed_home_is_reported`: `load_home` with a failing client sends
    `Ev::HomeFailed`, with the test client that the other tests of `net.rs`
    use.
- [ ] Run them, see them fail.
- [ ] Implement.
- [ ] Run everything. Commit: `feat(flood): a wall of mixes`

---

### Task 6: The button and "Full lyrics"

**Files:** `src/theme/parts.rs`, `src/app/pieces/player.rs`,
`src/app/pieces/more.rs`, `src/app/pieces/detail.rs`, the tests in
`timeline.rs`, `drawer.rs`, `own_colors.rs`, `detail.rs`,
`src/theme/flood.toml`, `API.md`, the older spec.

**Interfaces:**

```rust
// src/theme/parts.rs
// Button gets Detail = "detail", as the last word.
```

- `piece_controls`, arm `Button::Detail`. In the main view: icon
  `icons::ARROWS_OUT_SIMPLE`, tooltip "Full-screen player (F)". In the detail
  view: `icons::ARROWS_IN_SIMPLE`, "Minimize (Esc)". Both push
  `Want::Detail`. The button is never lit.
- `buttons_width`, `row_width` and `button_row` treat it like every other
  button. It is the last in Flood's list and so the first that `button_row`
  hides.
- `button_entry(Button::Detail)`: "Full-screen player" with
  `icons::ARROWS_OUT_SIMPLE` and `Want::Detail`.
- `find_missing`: `buttons` never contains `Button::Detail`. `detail` is
  false where a `controls` of the shown drawing lists `Button::Detail`,
  shown or hidden. So `more_entries` has the entry at most once.
- `tab_labels`: "Full lyrics" in place of "Text".

**`flood.toml`:** `[main.controls]` gets `"detail"` at the end of `buttons`.
In `[main.foot]` the last column becomes `"clamp(200, 52vw, 457)"`.
`[detail.controls]` does not change. That view has `close`.

**Docs:** `API.md`: `controls.buttons` in the table of options, the row of
`tabs` in the table of elements, "The detail view of Flood", "What a design
leaves out", and every other *Text* that means the drawer. The older spec:
the same places. Search both for `Text` and read each hit.

- [ ] **Tests** in `read.rs` and `player.rs`:
  - `detail_is_a_button`: `buttons = ["play", "detail"]` is read. Glass,
    Board and a theme without `buttons` have no `Button::Detail`.
  - `flood_has_a_button_for_the_full_screen_player`: at 1440 × 900 it is the
    rightmost button of `controls`, 42.0 right of the queue button. A click
    opens the detail view. Its tooltip is "Full-screen player (F)".
  - `the_volume_slider_is_as_long_as_before`: measure the slider on main at
    1440 × 900 first, then assert that number.
  - `the_button_goes_into_the_menu_first`: make the window narrower in steps
    of 20 points until `button_row` hides something. The first hidden button
    is `Button::Detail`, and the "…" menu has "Full-screen player" once.
  - `all_nine_fit_at_1440`: nothing is hidden, there is no "…".
  - `a_theme_without_the_button_gets_no_entry`: `find_missing` for Glass and
    Board has no `Button::Detail` in `buttons`. The list `ENTRIES` in
    `drawer.rs` passes untouched, apart from the new name below.
  - `a_detail_view_with_the_button_closes_itself`: a theme with `"detail"`
    in `[detail.controls]`. The button has the tooltip "Minimize (Esc)" and a
    click closes the view.
- [ ] **Tests** for the name:
  - `the_drawer_with_all_the_lyrics_is_called_full_lyrics` in `detail.rs`:
    Flood's detail view at 1440 × 900 shows the tabs "Full lyrics" and
    "Credits" and no text "Text". Glass shows "Lyrics".
  - `full_lyrics_fits_beside_the_names`: at 900 × 600, the narrowest window
    with the wide drawing, `names`, `tabs`, `levels` and `close` do not
    overlap and `names` is at least 200 wide.
    `everything_in_floods_detail_view_has_room` stays green.
  - Every existing test that expects "Text" for the drawer now expects "Full
    lyrics": `timeline.rs`, `own_colors.rs`, `detail.rs`, and in `drawer.rs`
    the labels, the list `ENTRIES` and the table of windows. Tests that
    expect "Lyrics" for a view without `levels` do not change.
- [ ] Run them, see them fail.
- [ ] Implement.
- [ ] Run everything, then `nix flake check -L`. One live run with
  `OXYTIDE_DEMO=1` in a headless sway at 1440 × 900 and 860 × 640: pictures of
  the main view at rest, with the pointer in the lower part, scrolled, with
  the wall of mixes, and of the detail view. Look at each. Commit:
  `feat(flood): a button for the full-screen player`
