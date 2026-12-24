# Theme Format Implementation Plan

**Goal:** One TOML file describes the arrangement, colours, fonts and shapes of the window. Today's look becomes such a file, and users can copy it, change it and see the change when they save.

**Architecture:** `src/theme/` reads a file into a `Design`: colours plus one drawing per view. `src/theme/layout.rs` turns a drawing and a window size into rectangles without touching egui's `Ui`. `src/app/pieces/` has one function per element, and `App::update` draws whatever the drawing names. The shipped `glass.toml` goes through the same reader as a user's file.

**Tech Stack:** Rust, egui/eframe 0.31, `toml` 1.2 (`toml::de::DeTable`, which gives a position for every key), `ab_glyph` 0.2 (already compiled as part of egui).

**Spec:** `docs/superpowers/specs/2026-12-23-design-themes-design.md`, step 3 of "Order of work".

## Two pull requests

- **Part A, Tasks 1 to 6:** the grid, the reader and Glass as a file. Users see no difference.
- **Part B, Tasks 7 to 12:** what a user's file can do beyond Glass, plus picker, reloading and copying.

Part A moves about 2,000 lines out of `src/app.rs`. It can be checked pixel by pixel only as long as nothing else changes with it, so it gets its own pull request.

## Global Constraints

- After Part A the app looks the same as before. After Part B it still does for everyone who has not picked a format 2 file.
- Colour themes without `format` keep their exact colours.
- A theme cannot run code, reach the network or read files outside the themes folder.
- A theme cannot lock the user out: every function that exists today stays reachable in every theme that is accepted.
- Smallest window: 960 × 600 points at 100 %, 480 × 300 at 200 %.
- The only new direct dependency is `ab_glyph`, in the version `Cargo.lock` already has.
- The WinAMP look (`src/winamp/`, `src/app/winamp_view.rs`) changes only where a moved function has a new path.
- Branch `feat/design-format`, started from `feat/design-roles` (pull request #7). Rebase onto upstream's `main` once #7 is merged. Part A's pull request is opened after that, otherwise it would show #7's changes too. Part B gets the branch `feat/theme-files` on top.
- `cargo test --workspace --locked`, `cargo check --package oxytide --no-default-features --locked` and `cargo clippy --workspace --all-targets --locked -- -D warnings` pass at the end of every task. `nix flake check -L` runs in Tasks 6 and 12.
- Commands run in the devshell: `nix --extra-experimental-features 'nix-command flakes' develop <repo> -c <command>`, without a `cd` before it.
- Never start, stop or measure the installed Oxytide. Test instances use `OXYTIDE_DEMO=1` and their own `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME` and `XDG_RUNTIME_DIR` (mode 0700), with an absolute `WAYLAND_DISPLAY`. Stop them by the PID that was started.
- Test windows open on a hidden workspace: `hyprctl eval 'hl.window_rule({ name = "oxytide-test", enabled = true, match = { class = "^(oxytide)$" }, workspace = "special:perf silent", float = true })'`, and `enabled = false` once at the very end. Only one script switches this rule.
- Conventional Commits, no co-author or generated-by lines. Comments only where the code cannot say it.
- Every command gets a timeout. Large files go to `~/.cache/scratch/`, not `/tmp`.

## Decisions the spec left open

1. **Missing sections.** The spec takes a missing `[main]` or `[detail]` from Flood, which does not exist yet. They come from the default theme, which is Glass until step 6. A file that wants to stay as it is should have both sections, and `API.md` says so.
2. **Things from later steps.** `flood`, `relief`, `timeline`, `levels`, `follow`, `[motion]` and `nav` with `style = "text"` are known names. A file that uses one is refused with `line 12: "relief" needs a newer version of Oxytide`. `[motion]` is only a warning, because nothing breaks without it.
3. **The drawer moves here from step 5.** Without it, a theme with no `queue`, `tabs` or `nav` would lose functions.
4. **No `nav`.** "Playlists" in the settings menu opens the library in the drawer. Step 4 replaces that with the wall of covers.
5. **`auto(name)`** is a new size: as large as that one element needs. It was meant for Glass's large cover, but there the title below became unreadable in low windows. Glass uses `auto` with an empty group of 180 points instead.
6. **Colour names.** `background`, `color` and `border_color` take every role of `[colors]` by name, not just `dark`, `mid` and `light`.
7. **Fonts.** Unbounded and Onest are added with Flood in step 4, the first theme that uses them. Until then `family` is `"Default"` or a file in the themes folder.
8. **`API.md`** describes the format in Part B, not in step 6, because users can write such files from then on.

## Review Focus

1. A font file is damaged but has the right ending: egui panics on it, so Oxytide must check it first and use the default font (Task 10, `a_broken_font_never_reaches_egui`).
2. An editor saves in two steps, so the file is empty or half written for a moment: the last good theme stays and no toast flashes (Task 11, `a_half_written_file_is_not_a_problem_yet`).
3. The user deletes or renames the theme in use while the app runs: the look stays until the next start, then the default is used (Task 11, `a_deleted_theme_stays_until_the_next_start`).
4. The window is very low or narrow: no rectangle has a negative size or lies outside, and play stays clickable (Task 2, `nothing_ends_up_outside_the_window`; Task 6, `play_can_be_clicked_in_every_window`; Task 9, `play_is_the_last_button_to_go`).
5. The queue opens or the detail view opens while a slider is dragged: the drag ends cleanly, because every element keeps its egui id in both views (Task 5, `controls_have_the_same_ids_in_both_views`; Task 6, `a_drag_on_the_seek_bar_goes_on_while_the_view_changes`).

## Files

| File | Job |
|------|-----|
| `src/theme/mod.rs` | `Look`, `look()`, `set_look()`, `Design` |
| `src/theme/color.rs` | Colour maths and the colours of a song, moved from `src/ui.rs` |
| `src/theme/layout.rs` | Sizes, drawings, `arrange` |
| `src/theme/read.rs` | A format 2 file into a `Design`, with line numbers |
| `src/theme/reader.rs` | Single values of a file, their positions and problems |
| `src/theme/parts.rs` | What a drawing is made of: elements, styles, options, and how to read them |
| `src/theme/old.rs` | Colour themes without `format`, moved from `src/theme_file.rs` |
| `src/theme/files.rs` | Themes folder, watching, copying |
| `src/theme/fonts.rs` | Checking font files and building `FontDefinitions` |
| `src/theme/glass.toml` | Today's look |
| `src/app/pieces/mod.rs` | Drawing a view: arrange, groups, clicks, one call per element |
| `src/app/pieces/{header,library,player,queue,detail,drawer}.rs` | The elements |

---

# Part A: Glass as a file

### Task 1: Colours move to the theme module

**Files:** Create `src/theme/color.rs`, `src/theme/old.rs`. Modify `src/theme/mod.rs`, `src/ui.rs`, `src/main.rs`, `src/login.rs`, `src/markdown.rs`, `src/app.rs`, `src/app/themes_ui.rs`. Delete `src/theme_file.rs`.

**Interfaces:**
- Produces: `theme::color::{to_hsl, from_hsl, luminance, contrast, lerp_color, with_alpha, glass, palette_from_rgba, theme_for, lerp_song, panel_solid_for}` with the signatures they have in `ui` today; `theme::Song` (today's `ui::Theme`); `theme::old::{CustomTheme, parse}`; four new fields of `Look`: `text_weak`, `menu_edge`, `code_ground`, `sign_in_text`, all `Color32`.

- [ ] **Step 1: Write the failing test** in `src/theme/mod.rs`

```rust
#[test]
fn glass_names_the_last_four_colours() {
    let l = Look::glass(Song::default());
    let mut v = egui::Visuals::dark();
    v.widgets.noninteractive.fg_stroke.color = l.text;
    v.widgets.noninteractive.weak_bg_fill = l.card;
    assert_eq!(l.text_weak, v.weak_text_color());
    assert_eq!(l.menu_edge, egui::Visuals::dark().widgets.open.bg_stroke.color);
    assert_eq!(l.code_ground, Color32::from_black_alpha(70));
    assert_eq!(l.sign_in_text, Color32::from_rgb(14, 15, 22));
}
```

Before writing it, read `apply_visuals`: the test must set the same fields that it sets, or `text_weak` gets another grey than today's.

- [ ] **Step 2: Run it.** `cargo test glass_names_the_last_four_colours`. Expected: does not compile, `no field text_weak`.
- [ ] **Step 3: Move the functions, add the fields.** `ui` keeps drawing and no longer defines colours. Replace the four `.weak()` calls in `src/app.rs` with `.color(look().text_weak)`; the one in `winamp_view.rs` stays. Set `widgets.open.bg_stroke` in `apply_visuals` from `menu_edge`.
- [ ] **Step 4: Check that the cycle is gone.** `grep -rn 'crate::ui' src/theme/`. Expected: no output.
- [ ] **Step 5: Run all tests and clippy.** Expected: pass, `glass_keeps_the_colours_of_theme_files` included.
- [ ] **Step 6: Commit.** `refactor(theme): move the colours out of the drawing code`

### Task 2: The grid

**Files:** Create `src/theme/layout.rs`.

**Interfaces:**
- Produces:

```rust
pub enum Length { Points(f32), Vw(f32), Vh(f32), Percent(f32) }
pub enum Size { Fixed(Length), Clamp(Length, Length, Length), Fr(f32), Auto, AutoOf(String) }
pub enum Align { Start, Center, End }
pub struct Drawing {
    pub columns: Vec<Size>, pub rows: Vec<Size>,
    pub column_gap: Length, pub row_gap: Length,
    pub padding: [Length; 4],            // top, right, bottom, left
    pub align: Align, pub valign: Align, // where the grid lies if it is smaller than its area
    pub cells: Vec<Cell>,
}
pub struct Cell { pub name: String, pub columns: Range<usize>, pub rows: Range<usize>, pub what: What }
pub enum What { Group(Box<Drawing>, GroupStyle), Piece(Piece) } // GroupStyle and Piece: Task 3
pub struct Placed<'a> { pub cell: &'a Cell, pub rect: Rect }

pub fn parse_size(text: &str) -> Result<Size, String>;
pub fn parse_layout(text: &str) -> Result<(usize, usize, Vec<(String, Range<usize>, Range<usize>)>), String>;
/// Parents come before their children. `measure` gets an element and the room left for it,
/// and answers with the size it needs; zero means that it is not there now.
pub fn arrange<'a>(drawing: &'a Drawing, area: Rect, window: Vec2, measure: &mut dyn FnMut(&Cell, Vec2) -> Vec2) -> Vec<Placed<'a>>;
```

For this task `GroupStyle` and `Piece` are empty structs.

The rules of `arrange`, for each group from the outside in:

1. Take the padding off. `%` refers to what is left, `vw` and `vh` to the window.
2. Columns first, then rows. A row's `auto` is measured with the width its cell has by then.
3. An `auto` track is as large as the largest cell that lies in this track alone. A group is measured by adding up its own tracks. `auto(name)` looks at that cell only. The room given to `measure` is what the fixed tracks, gaps and other `auto` tracks leave, in both directions.
4. An `auto` track with nothing in it, or only cells of size zero, disappears together with one gap. Tracks of any other size stay even if they are empty.
5. `fr` tracks share the rest by weight.
6. If the other tracks need more than there is, `fr` tracks get 0, and tracks and gaps shrink by the same factor.
7. An area reaches from the start of its first track that is still there to the end of its last one. A gap next to a track that disappeared does not count: with the queue closed, header and player bar end where the page ends.
8. A cell whose tracks have all disappeared is not in the result, and neither are its children.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn sizes_are_read() // "190", "1fr", "2.5fr", "30vh", "3.2vw", "42%", "auto", "auto(cover-large)", "clamp(280, 42%, 560)"
#[test] fn bad_sizes_are_refused() // "", "-4", "NaN", "inf", "0fr", "12px", "clamp(1, 2)", "clamp(auto, 1, 2)", "clamp(9, 5, 1)"
#[test] fn a_name_in_neighbouring_cells_is_one_area()
#[test] fn areas_must_be_rectangles()   // "a a\na b" → `"a" is not a rectangle`
#[test] fn every_row_needs_the_same_number_of_cells() // → `row 2 has 3 cells, row 1 has 2`
#[test] fn more_than_32_rows_or_columns_are_refused()
#[test] fn an_empty_auto_column_takes_its_gap_with_it()
#[test] fn an_area_ends_with_its_last_track_that_is_there()
#[test] fn fr_shares_what_is_left()     // 100 wide, ["20", "1fr", "3fr"], gap 0 → 20, 20, 60
#[test] fn percent_is_of_the_surrounding_drawing()
#[test] fn too_much_shrinks_in_proportion() // 100 wide, ["150", "50"] → 75, 25
#[test] fn a_group_is_measured_by_what_is_in_it()

#[test]
fn nothing_ends_up_outside_the_window() {
    for (w, h) in [(480.0, 300.0), (960.0, 600.0), (1800.0, 640.0), (640.0, 1400.0), (3840.0, 2160.0), (1.0, 1.0)] {
        // the drawing: every kind of size, a group three deep, measure answers 200 × 90
        for p in arrange(&everything(), window(w, h), vec2(w, h), &mut |_, _| vec2(200.0, 90.0)) {
            assert!(p.rect.width() >= 0.0 && p.rect.height() >= 0.0, "{w}×{h}: {:?}", p.rect);
            assert!(window(w, h).expand(0.01).contains_rect(p.rect), "{w}×{h}: {} {:?}", p.cell.name, p.rect);
        }
    }
}
```

- [ ] **Step 2: Run them.** `cargo test theme::layout`. Expected: do not compile, then fail one by one.
- [ ] **Step 3: Implement `src/theme/layout.rs`.**
- [ ] **Step 4: Run them.** Expected: pass.
- [ ] **Step 5: Commit.** `feat(theme): lay a window out from a drawing`

### Task 3: The reader and `glass.toml`

**Files:** Create `src/theme/read.rs`, `src/theme/reader.rs`, `src/theme/parts.rs`, `src/theme/glass.toml`. Modify `src/theme/mod.rs`, `src/theme/layout.rs`.

**Interfaces:**
- Consumes: Task 2's types and `parse_size`, `parse_layout`.
- Produces:

```rust
pub struct Design { pub name: String, pub author: String, pub description: String,
    pub colors: Colors, pub shape: Shape, pub main: View, pub detail: View, pub warnings: Vec<Problem> }
pub struct Problem { pub line: usize, pub text: String } // Display: `line 24: …`
pub struct Shape { pub radius: f32, pub gap: f32, pub border: f32 } // 0..=64, 0..=64, 0..=8
pub struct View { pub background: Background, pub wide: Drawing, pub narrow: Vec<(f32, Drawing)> }
impl View { pub fn drawing(&self, width: f32) -> &Drawing }
pub enum Background { Cover, Fluid, Color(ColorRef) }
pub struct ColorRef { pub base: ColorName, pub opacity: f32 } // ColorName: Hex(Color32) or a role
pub enum Colors { Glass { from_cover: bool, fixed: Option<CustomTheme> } } // Duo: Task 7
pub struct Style { pub font: Option<Font>, pub size: Option<TextSize>, pub color: Option<ColorRef>,
    pub background: Option<ColorRef>, pub border_color: Option<ColorRef>, pub radius: Option<f32>, pub border: Option<f32>,
    pub padding: [Length; 4], pub align: Align, pub valign: Align, pub click: Option<Click>, pub drag: Option<Drag> }
pub struct GroupStyle(pub Style);
pub struct Piece { pub element: Element, pub style: Style, pub options: Options }
pub enum Element { Content, Nav, Home, Search, Settings, Cover, Title, Artist, Time, Status, Controls, Seek, Lyrics, Queue, Tabs, Close }

pub fn read(text: &str) -> Result<Design, Problem>;
pub fn glass() -> &'static Design; // OnceLock over include_str!("glass.toml")
impl Design { pub fn with_old_colors(theme: CustomTheme) -> Design } // Glass's drawings, this file's colours
```

Rules that the tests pin down:

- Read into `toml::de::DeTable`; every message has the line of the key or value it is about. Syntax errors use the span of `toml`'s error.
- Limits: 64 KB per file, at most 8 narrow drawings per view, groups three deep, names of small letters, digits, `-` and `_`, starting with a letter.
- A name in a layout is an element if the part before the first `-` is one, otherwise a group, and a group needs a section with a `layout`. Unknown name without a section: `"titel" is not an element, did you mean "title"?`, if one is at most two letters away.
- `layout`, `rows`, `columns`, `narrow` and the names of the common keys cannot be names of groups.
- A section whose name is in no drawing of its view, an unknown key, and a key that does nothing on this element are warnings.
- Required: `name`; `content` and `controls` with `play` in `[main]`; `nav` or `settings` in `[main]`. This holds for every narrow drawing too.
- `gap` keys default to `shape.gap` in a view and to 0 in a group. `radius` and `border` count only where there is a `background`, and default to `[shape]`.
- `size` of a `cover` is its longest side, and `%` in it refers to the smaller side of the room it gets. An element that is smaller than its area starts at the left and is centred vertically, unless `align` and `valign` say otherwise. A group starts at the top left.
- `padding` takes one value, two (top and bottom, sides) or four (top, right, bottom, left).

`src/theme/glass.toml`:

```toml
format = 2
name = "Glass"
author = "oxytide"
description = "Dark glass over the blurred cover."

[colors]
source = "cover"
recipe = "glass"

[shape]
radius = 16
gap = 12
border = 1

[main]
background = "cover"
padding = 12
columns = ["auto", "1fr", "auto"]
rows = ["44", "1fr", "88"]
layout = """
top top     top
nav content queue
bar bar     bar
"""

[main.top]
columns = ["44", "1fr", "clamp(300, 42%, 520)", "1fr", "44"]
rows = ["1fr"]
layout = ". . search . settings"

[main.nav]
background = "panel"
padding = [12, 8]

[main.content]
background = "panel"
padding = [18, 26]

[main.queue]
background = "panel"
padding = [12, 10]

[main.bar]
background = "panel"
padding = [10, 18]
click = "detail"
columns = ["1fr", "clamp(280, 42%, 560)", "1fr"]
column_gap = 16
rows = ["1fr"]
layout = "song transport controls-side"

[main.song]
columns = ["56", "1fr"]
column_gap = 13
rows = ["1fr"]
layout = "cover words"

[main.cover]
size = 56
radius = 8

[main.words]
valign = "center"
row_gap = 2
columns = ["1fr"]
rows = ["auto", "30", "auto"]
layout = """
title
artist
status
"""

[main.title]
font = "strong"
size = 15

[main.artist]
size = 13
color = "text_dim"

[main.status]
size = 10.5
color = "accent"
show = ["crossfade", "jam"]

[main.transport]
valign = "center"
row_gap = 2
columns = ["1fr"]
rows = ["42", "20"]
layout = """
controls
seek
"""

[main.controls]
align = "center"
buttons = ["shuffle", "previous", "play", "next", "repeat"]

[main.controls-side]
align = "end"
buttons = ["like", "volume", "queue"]

[detail]
background = "cover"
padding = 12
columns = ["1fr"]
rows = ["44", "1fr", "88"]
layout = """
top
card
bar
"""

[detail.top]
columns = ["44", "1fr", "clamp(300, 42%, 520)", "1fr", "44"]
rows = ["1fr"]
layout = "home . search . settings"

[detail.card]
background = "panel_clear"
padding = [18, 26]
columns = ["50%", "1fr"]
column_gap = 20
rows = ["38", "1fr"]
row_gap = 13
layout = """
head head
art  lyrics
"""

[detail.head]
columns = ["38", "1fr", "auto"]
rows = ["1fr"]
layout = "close . tabs"

[detail.tabs]
style = "switch"

[detail.art]
valign = "center"
padding = [7, 20, 11, 20]
columns = ["1fr", "auto", "0", "1fr"]
rows = ["auto", "16", "76"]
layout = """
. cover-large .           .
. at-least    .           .
. words-large words-large .
"""

[detail.at-least]
columns = ["180"]
layout = "."

[detail.cover-large]
size = 620
radius = 14
effects = true

[detail.words-large]
row_gap = 4
columns = ["1fr"]
rows = ["auto", "30"]
layout = """
title-large
artist-large
"""

[detail.title-large]
font = "display"
size = 28

[detail.artist-large]
size = 17
color = "text_dim"

[detail.lyrics]
style = "column"
```

The sections `[detail.bar]`, `song`, `cover`, `words`, `title`, `artist`, `status`, `transport`, `controls` and `controls-side` follow with the same content as in `[main]`. A test compares the two, so that they cannot drift apart.

- [ ] **Step 1: Write the failing tests** in `src/theme/read.rs`. The first one compares the grid with the code it replaces, so the old formulas are written out in it:

```rust
/// Header, library, page, queue panel and player bar as `App::update` placed them before.
fn before(w: f32, h: f32, open: f32, queue: bool) -> [(&'static str, Rect); 5] {
    let g = 12.0;
    let header = Rect::from_min_max(pos2(g, g), pos2(w - g, g + 44.0));
    let bar = Rect::from_min_max(pos2(g, h - g - 88.0), pos2(w - g, h - g));
    let mut body = Rect::from_min_max(pos2(g, header.bottom() + g), pos2(w - g, bar.top() - g));
    let nav = Rect::from_min_size(body.min, vec2(72.0 + 164.0 * open, body.height()));
    body.min.x = nav.right() + g;
    let panel = Rect::from_min_max(pos2(body.right() - if queue { 330.0 } else { 0.0 }, body.top()), body.max);
    if queue { body.max.x = panel.left() - g; }
    [("top", header), ("nav", nav), ("content", body), ("queue", panel), ("bar", bar)]
}

#[test]
fn glass_puts_everything_where_it_was() {
    for (w, h) in [(960.0, 600.0), (1080.0, 720.0), (1920.0, 1080.0)] {
        for open in [0.0, 0.5, 1.0] {
            for queue in [false, true] {
                let now = place(&glass().main, w, h, open, queue); // name → Rect
                for (name, rect) in before(w, h, open, queue) {
                    match now.get(name) {
                        Some(r) => assert!(near(*r, rect, 0.01), "{w}×{h} {name}: {r:?}, was {rect:?}"),
                        None => assert!(name == "queue" && !queue, "{name} is missing"),
                    }
                }
            }
        }
    }
}
```

`the_player_bar_keeps_its_three_columns` and `the_large_cover_stays_where_it_was` do the same with the formulas for `mid_rect`, `left_rect` and `right_rect` in `player_bar` and for `cover_rect`, `text_rect` and `right` in `now_playing_view`. The others:

```rust
#[test] fn glass_has_no_warnings()
#[test] fn the_player_bar_is_the_same_in_both_views()
#[test] fn a_typo_names_the_line_and_the_right_word()   // "titel" in line 24
#[test] fn a_missing_play_button_is_refused()           // also when only a narrow drawing lacks it
#[test] fn settings_must_be_reachable()
#[test] fn unknown_keys_are_warnings()
#[test] fn sections_nobody_draws_are_warnings()
#[test] fn a_group_four_deep_is_refused()
#[test] fn a_narrow_drawing_takes_what_it_leaves_out_from_the_wide_one()
#[test] fn the_narrowest_drawing_that_fits_is_used()    // below 900 and 640: 1000 wide, 800 first, 600 second
#[test] fn parts_of_later_versions_say_so()             // relief, timeline, levels, flood
#[test] fn a_missing_view_comes_from_the_default_theme()
#[test] fn old_files_keep_their_colours_and_get_glasss_drawings()

#[test]
fn broken_files_never_crash_the_reader() {
    let text = include_str!("glass.toml");
    for end in 0..text.len() { if let Some(cut) = text.get(..end) { let _ = read(cut); } }
    // and 20,000 copies with one to four bytes replaced, from a fixed seed
}
```

- [ ] **Step 2: Run them.** `cargo test theme::`. Expected: fail.
- [ ] **Step 3: Implement the reader.** The random copies need no crate: a xorshift with a fixed seed inside the test does.
- [ ] **Step 4: Run them.** Expected: pass. If a rectangle differs, change `glass.toml` or the grid, never `before`. The numbers in `glass.toml` have been worked out against the old formulas with a throwaway script, at 960 × 600, 1080 × 720, 1440 × 900 and 1920 × 1080, without a difference.
- [ ] **Step 5: Commit.** `feat(theme): read a whole design from a file`

### Task 4: The main view draws from the grid

**Files:** Create `src/app/pieces/{mod,header,library,player,queue}.rs`. Modify `src/app.rs`.

**Interfaces:**
- Consumes: `arrange`, `View::drawing`, `glass()`.
- Produces:

```rust
// src/app/pieces/mod.rs
impl App {
    /// Draws a whole view and carries out what was clicked.
    pub(super) fn draw_view(&mut self, ui: &mut Ui, view: &View);
    fn measure(&self, ui: &Ui, piece: &Piece, room: Vec2) -> Vec2;
    fn draw_piece(&mut self, ui: &mut Ui, cell: &Cell, piece: &Piece);
}
pub struct PieceRects { pub settings: Option<Rect>, pub search: Option<Rect>, pub controls: Option<Rect> }
```

- `App` keeps the design in an `Arc<Design>` and clones the `Arc` at the start of a frame, so that elements can borrow `self` mutably.
- Each element is `fn piece_<name>(&mut self, ui: &mut Ui, piece: &Piece)`. The bodies come from `header`, `library`, `player_bar` and `queue_panel`, whose names go away.
- A group is drawn by `section` (background, clipping), and its click area is registered before its children, so buttons and links inside win.
- Egui ids come from the element's name in the drawing, not from its place in it.
- `measure`: `nav` 72 to 236 points as `sidebar_t` grows; `queue` 330 while `queue_open`, otherwise zero; text by its galley; `status` zero if it has nothing to say; `cover` the largest square in the room, limited by `size`.
- The smallest group around `title` has the song's menu on the right mouse button.
- The settings menu opens at `PieceRects::settings`, below it, or above it if there is more room. The offline note lies left of it. The toast sits three gaps above the group around `controls` if that touches the lower edge of the window, otherwise three gaps above the edge. For Glass all three are exactly where they are today.

- [ ] **Step 1: Take the pictures of today's app.** Rebuild the picture scripts from step 2 of the overhaul: 34 scenes in demo mode (`liked`, `home`, `search`, `playlist`, `artist`, `rewind`, `import`, `queue`, `jam`, `now`, `credits`, every settings tab, every dialog, the toast, offline, the sign-in) with the binary of `feat/design-roles`, at 1440 × 900. Take them twice; the pixels that differ between the two runs are each scene's limit. Add `sidebar`, `queue` and `now` at 960 × 600 and 1920 × 1080. Mask the random hint of the search field.
Expected: 40 pictures and a `limits.json`, in `~/.cache/scratch/format/`.

- [ ] **Step 2: Write the failing tests** in `src/app/pieces/mod.rs`, with the headless `egui::Context` that the tests in `src/app.rs` already use

```rust
#[test] fn a_click_on_the_bar_opens_the_detail_view()
#[test] fn a_click_on_a_button_in_the_bar_does_not()
#[test] fn a_closed_queue_takes_no_room()
#[test] fn the_settings_menu_opens_at_its_button()       // button at the bottom left: menu above it, inside the window
#[test] fn the_toast_stays_clear_of_the_controls()       // controls at the top: toast near the lower edge
```

- [ ] **Step 3: Run them.** Expected: fail.
- [ ] **Step 4: Move the elements** one by one, building after each: `queue`, `nav`, then the header's three, then the player bar's.
- [ ] **Step 5: Run the tests and compare the pictures.** Expected: tests pass, every picture within its limit. `now` and `credits` still come from the old code.
- [ ] **Step 6: Commit.** `refactor(app): draw the main view from the theme's grid`

### Task 5: The detail view draws from the grid

**Files:** Create `src/app/pieces/detail.rs`. Modify `src/app.rs`, `src/app/pieces/mod.rs`.

**Interfaces:**
- Consumes: `draw_view` and the elements of Task 4.
- Produces: `piece_close`, `piece_tabs`, `piece_lyrics` (style `column`, shows the credits while `now_tab` is `Credits`), and `effects` on `piece_cover`, which draws with `self.cover3d`. `now_playing_view` and `section`'s callers in `App::update` go away. `App::update` calls `draw_view` with `design.main` or `design.detail`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn controls_have_the_same_ids_in_both_views()
#[test] fn closing_the_detail_view_works_by_button_escape_and_bar()
#[test] fn the_large_cover_loads_the_large_picture()     // the 750 one is requested, the 56-point cover asks for 320
#[test] fn a_low_window_keeps_the_large_cover_inside()   // 960 × 600 and 480 × 300
```

- [ ] **Step 2: Run them.** Expected: fail.
- [ ] **Step 3: Move the detail view.**
- [ ] **Step 4: Run the tests and compare the pictures.** Expected: pass, all 40 within their limits. The edge of the large cover may differ by 1 of 255, because its place is now a sum of other numbers.
- [ ] **Step 5: Commit.** `refactor(app): draw the full-screen player from the theme's grid`

### Task 6: Prove it and open the first pull request

- [ ] **Step 1: Prove that the file is what is drawn.** In a throwaway worktree, change `glass.toml`: bar at the top, `nav` on the right, `gap = 30`, the large cover on the right of the lyrics. Take `liked`, `queue`, `now`, `settings-appearance` and the settings menu.
Expected: everything moved, nothing overlaps, menus and toast are next to their elements. Whatever stayed in place is still hard-coded; fix it in Task 4 or 5's code.
- [ ] **Step 2: Tray.** With `OXYTIDE_DEMO_TRAY` and `close_to_tray` on, close the window and open it through the test instance's own tray icon. Expected: the same picture as before.
- [ ] **Step 3: CPU.** Measure `today-main` and the full-screen player in release builds of `feat/design-roles` and this branch, in the order old, new, new, old, about a minute each. Use `probe/measure.sh` from the branch `probe/flood`, and cherry-pick commit `2fe8bbe` into two throwaway worktrees for it.
Expected: at most 5 % above the old value, or within its spread. If it is more, keep the result of `arrange` until the window's size, `sidebar_t`, the queue panel, the song or the design changes.
- [ ] **Step 4: Review.** Someone who did not write the code reviews the whole part, with this plan's Review Focus.
- [ ] **Step 5: All checks**, `nix flake check -L` included. Expected: pass.
- [ ] **Step 6: Open the pull request** against `wildesPepega/oxytide` once #7 is merged. It says that nothing looks different yet and how that was checked.

---

# Part B: Files that users write

### Task 7: Colours of one's own

**Files:** Modify `src/theme/{color,mod,read}.rs`, `src/app.rs`, `src/app/pieces/mod.rs`.

**Interfaces:**
- Produces: `Colors::Duo { from_cover: bool, fixed: Duo, roles: Roles }`; `struct Duo { dark, mid, light: Color32 }`; `color::duo_for(palette: [Color32; 3]) -> Option<Duo>` (`None` for a grey cover); `color::readable(text: Color32, ground: Color32) -> Color32`; `Look::duo(duo: Duo, roles: &Roles, shape: &Shape) -> Look`; `theme::with_look<R>(look: Look, f: impl FnOnce() -> R) -> R`.

Default of each role under `recipe = "duo"`, where a percentage is an opacity: `background` dark, `text` light, `text_dim` light 80 %, `text_weak` light 60 %, `accent` light, `on_accent` dark, `accent_dim` light 27 %, `card` light 6 %, `card_hover` light 12 %, `line` light 14 %, `edge` light 16 %, `glare` light, `panel` dark, `panel_clear` dark 60 %, `panel_solid` dark, `menu_edge` light 30 %, `code_ground` light 8 %, `sign_in_text` dark. `danger`, `warn` and `ok` keep Glass's values. Every role can be set in `[colors]`.

- `duo_for`: `dark` has the hue of `palette[0]` at 8 to 16 % lightness. `light` has the hue of the entry with the largest product of saturation and hue distance to it, lightened until its contrast to `dark` is at least 7. `mid` lies halfway and keeps the main colour's saturation.
- While the song changes, the three colours glide as today's do.
- `readable` moves a colour towards black or white, whichever needs the smaller step, until the contrast is 4.5. It applies to `text`, `text_dim` and `accent` on `panel` over `background`, and to an element's `color` on the nearest `background` around it. Glass keeps its own rules, so its colours do not move.
- An element's `color` replaces `text` for everything it draws, and `text_dim` with 70 % of it, by way of `with_look`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn light_can_be_read_on_dark()                   // contrast ≥ 7 for 2,000 palettes from a fixed seed
#[test] fn a_grey_cover_uses_the_files_colours()
#[test] fn a_light_theme_stays_light()                   // dark = "#f4efe6", light = "#1b1a18"
#[test] fn unreadable_text_is_moved_until_it_can_be_read()
#[test] fn an_elements_colour_stays_in_that_element()    // look() after with_look is the one from before, also after a panic
#[test] fn colours_take_an_opacity()                     // "light 80%", "#fff 50%"; "light 180%" is refused
#[test] fn matching_the_cover_can_be_switched_off()      // cfg.theme_from_cover = false → the file's colours
```

- [ ] **Step 2: Run them.** Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests and compare Glass's pictures.** Expected: pass, unchanged.
- [ ] **Step 5: Commit.** `feat(theme): colours, light themes and colours per element`

### Task 8: What elements can do beyond Glass

**Files:** Modify `src/app/pieces/*.rs`, `src/theme/read.rs`. Create `src/theme/testdata/board.toml`.

- `title` and `artist`: `size = "fit"` is the largest size at which the text fills at most the area's width and height, in steps of 4 points, at least 12. Sizes above 100 cost memory in every font they are drawn with, so one view keeps to the limit of two of them, fitted ones included, also while the window is resized.
- `time`: `1:23 / 3:46`. `status`: `show` picks from `quality`, `crossfade`, `jam`.
- `controls`: any order and choice of `buttons`, including all eight in one row.
- `content`: `rows = "covers"` gives song rows of 46 points with a cover of 36. `"text"` is today's list and the default.
- `lyrics`: `style = "line"` shows the sung line in one or two lines of text, and nothing if the song has no timed lyrics.
- `drag = "seek"` on a group or element: the full window width is the full song. The song jumps when the mouse is let go, and the time shows the new place until then.
- `click = "play"`, `"detail"` and `"none"` on every group and element.

`board.toml` is the counter-example to Glass: light, square, no gaps, a border of 2, player at the top with a `fit` title, `nav` on the right, all eight buttons in one row, song rows with covers, a narrow drawing below 900 without `nav`, and a detail view with the cover on the right.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn board_has_no_warnings()
#[test] fn a_fitted_title_fills_its_area_and_never_leaves_it()  // 1, 20 and 200 letters; 480 to 1920 wide
#[test] fn dragging_seeks_when_the_mouse_is_let_go()
#[test] fn a_link_inside_a_dragged_group_still_works()
#[test] fn rows_with_covers_draw_only_what_is_in_view()          // 500 songs, as in a_long_list_draws_only_the_songs_in_view
#[test] fn the_sung_line_takes_no_room_without_timed_lyrics()
#[test] fn keys_that_do_nothing_here_are_warnings()              // font on nav, size on queue
```

- [ ] **Step 2: Run them.** Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Look at Board.** All 40 scenes with `OXYTIDE_SHOT_THEME=board`, plus `liked` and `now` at 860 × 640, looked at one by one. Expected: nothing overlaps, everything can be read, no rounded corner, no dark leftover from Glass.
- [ ] **Step 5: Commit.** `feat(theme): sizes, lines, drags and rows with covers`

### Task 9: Every function stays within reach

**Files:** Create `src/app/pieces/drawer.rs`. Modify `src/app/pieces/{mod,player}.rs`, `src/app.rs`.

**Interfaces:**
- Produces: `enum Drawer { Queue, Jam, Text, Credits, Library }`; `App::drawer: Option<Drawer>`; `App::open_drawer(&mut self, what: Drawer)`.

The drawer is 360 points wide, or the window's width if that is less. It comes from the right in 0.24 seconds, lies above both views and below dialogs, and closes with its button, Esc or a click beside it. Its contents are the existing panels.

| Not in the theme | Where it is instead |
|------------------|---------------------|
| `search` | Field at the top of the search page; Ctrl + F and "Search" in the settings menu open it |
| `queue` | The queue button opens the drawer |
| `queue` and `status` | "Open the jam" in the settings menu opens the drawer |
| `tabs` | "Lyrics" and "Credits" in the "…" menu open the drawer |
| `close` | Button in the top right corner of the detail view |
| `nav` | "Home" and "Playlists" in the settings menu; "Playlists" opens the library in the drawer |
| `settings` in the current view | Ctrl + , |
| Anything that opens the detail view | F, and an entry in the "…" menu |

- `controls` shows a "…" button at its end if one of these entries is needed or if its buttons do not fit. What does not fit goes into the menu, from the end of the list. `play` always stays.
- `tabs` with `style = "drawer"` opens the drawer instead of switching the column.
- F and Ctrl + , go into `shortcuts`, so they do nothing while text is typed. F in the detail view closes it. Both are added to the list of keys in the README.

- [ ] **Step 1: Write the failing tests**

```rust
/// Every function of today's app, and how to get to it in a theme that has only
/// `content`, `controls` with `play`, and `settings`.
#[test] fn the_smallest_theme_reaches_everything()
#[test] fn play_is_the_last_button_to_go()          // 480, 200, 90 and 42 points wide
#[test] fn glass_needs_no_extra_menu()              // 960 × 600 and up: no "…"
#[test] fn escape_closes_the_drawer_before_the_detail_view()
#[test] fn keys_do_nothing_while_typing()
```

The list for the first test: home, search, every playlist, a new playlist, import, downloads filter, settings, Rewind, sign-out, WinAMP look, starting, joining and opening a jam, detail view, lyrics, credits, queue (jump, remove, clear), like, volume, shuffle, repeat, previous, next, seek, the song's menu. Seek and volume have keys, and the song's menu gets an entry in "…".

- [ ] **Step 2: Run them.** Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run the tests, compare Glass's pictures, and click through the smallest theme** with `OXYTIDE_SHOT_CLICK`. Expected: pass, Glass unchanged.
- [ ] **Step 5: Commit.** `feat(app): keep every function reachable in every theme`

### Task 10: Fonts from the themes folder

**Files:** Create `src/theme/fonts.rs`. Modify `Cargo.toml`, `src/ui.rs`, `src/theme/read.rs`, `src/app.rs`.

**Interfaces:**
- Produces: `struct FontChoice { family: Family, weight: u16 }`, `enum Family { Default, File(String) }`; `fonts::load(dir: &Path, name: &str) -> Result<Vec<u8>, String>`; `fonts::definitions(design: &Design, files: &Loaded) -> egui::FontDefinitions`.

- `[fonts]` has `text`, `strong` and `display`, and an element's `font` names one of them.
- A file name ends in `.ttf` or `.otf` and has no `/`, `\`, `:` and no leading dot. The file is at most 5 MB, a regular file, and not a link that leads out of the folder.
- `load` parses the file with `ab_glyph::FontRef::try_from_slice`, checks that `units_per_em` is between 16 and 16384, and lays out and outlines the letters from space to `~` inside `catch_unwind`. Only then does egui get it.
- The user's font comes first in its family and today's fonts after it, icons included. A missing or broken font is a warning, and the default font takes its place.
- `set_fonts` is called only if the fonts differ from the current ones, because it throws away the font texture.
- `weight` is read and kept, but does nothing before step 4.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_broken_font_never_reaches_egui()        // cut off at every 97th byte, 2,000 damaged copies, an empty file, a PNG named .ttf
#[test] fn font_names_cannot_leave_the_folder()      // "../x.ttf", "/etc/x.ttf", "a/b.ttf", "C:x.ttf", ".x.ttf", a link to a file outside
#[test] fn a_font_without_a_letter_falls_back()      // a check mark and an icon still have glyphs
#[test] fn the_same_fonts_are_not_set_again()
```

The first test runs `egui::Context::run` with the definitions and draws text, so a font that gets through and then panics fails it.

- [ ] **Step 2: Run them.** Expected: fail. Without the check, the first one panics inside epaint with `Error parsing … font file`.
- [ ] **Step 3: Implement.** `ab_glyph = "0.2"` in `Cargo.toml`; `cargo build --locked` must still accept `Cargo.lock` after its one new line.
- [ ] **Step 4: Run the tests, then compare Glass's pictures.** Expected: pass, unchanged.
- [ ] **Step 5: Commit.** `feat(theme): fonts from the themes folder`

### Task 11: Picker, reloading and copying

**Files:** Create `src/theme/files.rs`. Modify `src/app/themes_ui.rs`, `src/app/settings_view.rs`, `src/app.rs`, `src/theme/old.rs`.

**Interfaces:**
- Produces:

```rust
pub enum Found { Design(Arc<Design>), Problem(String) }
pub fn discover(dir: &Path) -> Vec<(String, Found)>;          // ids sorted, at most 100
pub fn choose(id: &str, found: &[(String, Found)]) -> Arc<Design>; // "" and unknown: the default; "builtin:glass"
pub struct Watch { .. }
impl Watch { pub fn check(&mut self, now: Instant) -> Option<Result<Arc<Design>, Problem>> }
pub fn copy(dir: &Path, name: &str, text: &str) -> io::Result<String>; // the new id
```

- **Picker.** Glass, then the user's themes. Picking Glass stores `builtin:glass`, so that it stays when the default becomes Flood; a config that never chose keeps its empty value. A `:` cannot be part of a file's id, so the two never clash. Problems are listed below as today, with line and reason, and warnings under the theme in use.
- **Watching.** Once a second while the window is visible, compare time and size of the theme in use and of its font files. A change is read only once the file has stayed the same for one more check, which covers editors that write in two steps. If it is broken, the last good design stays and a toast says `midnight.toml, line 24: …`, once per version of the file. A deleted file changes nothing until the next start. "Reload" stays, for new files.
- **Copying.** "Copy this theme" writes the text of the current theme with ` copy` added to its name, under an id made from the name (`glass-copy`, then `glass-copy-2`), and never over an existing file. It then picks the copy and opens the folder. A colour theme is copied as a colour theme.
- **Settings.** "Cover backdrop" and "Fluid gradient" show only if a view has the background `cover`; transition, reflection and foil only if the detail view has a cover with `effects`; "Depth blur" only if it has `lyrics` as a `column`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn saving_changes_the_running_theme()
#[test] fn a_half_written_file_is_not_a_problem_yet()
#[test] fn a_broken_version_keeps_the_last_good_one_and_says_why_once()
#[test] fn a_deleted_theme_stays_until_the_next_start()
#[test] fn a_changed_font_reloads_the_theme()
#[test] fn a_copy_is_the_same_design_under_a_new_name()
#[test] fn a_copy_never_overwrites_a_file()
#[test] fn no_choice_and_glass_are_two_things()          // "" and "builtin:glass"
#[test] fn settings_that_do_nothing_are_hidden()
```

`Watch::check` takes the time as an argument, so no test has to sleep.

- [ ] **Step 2: Run them.** Expected: fail.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Try it in the running demo.** Pick Glass, copy it, change `gap` to 30 in the copy and save, then break the file, then repair it. Expected: the gaps change within about two seconds, the toast names the line, the repaired version appears.
- [ ] **Step 5: Commit.** `feat(theme): pick, copy and reload whole designs`

### Task 12: Documentation, proof and the second pull request

**Files:** Modify `API.md`, `README.md`. Create `examples/themes/board.toml` (from the test data; the tests read it from there afterwards).

- [ ] **Step 1: Write the format's section in `API.md`:** an example, the drawing, all sizes, a table of the elements with their options and defaults, the common keys, all colour roles with their defaults, fonts, limits, what is refused and what only warned about. The colour themes keep their section.
- [ ] **Step 2: Write the test `the_documentation_knows_every_key`.** It reads `API.md` and looks for every element, option, common key and role that the reader accepts. Run it, watch it fail with one name taken out of the table, put the name back.
- [ ] **Step 3: Compare the pictures** of Glass and the three colour themes with those from before Part A. Expected: within their limits, apart from `settings-appearance`, which has the new picker.
- [ ] **Step 4: CPU**, as in Task 6, for Glass and Board. Expected: Glass as in Task 6; Board at most 10 % above it.
- [ ] **Step 5: Review** by two people who did not write the code, with this plan's Review Focus and the anti-goals of the spec.
- [ ] **Step 6: All checks**, `nix flake check -L` included. Expected: pass.
- [ ] **Step 7: Open the pull request** with two pictures, Glass and Board. It is not merged by us.
- [ ] **Step 8: Clean up.** Switch the Hyprland rule off, stop the test instances by PID, remove `~/.cache/scratch/format` and the throwaway worktrees.
