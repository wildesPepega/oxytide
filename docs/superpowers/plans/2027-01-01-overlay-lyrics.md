# Lyrics in the overlay: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task by task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The stream overlay can show the line being sung above the card, or the lyrics alone
as a source of their own.

**Architecture:** `/overlay.json` names the address of the lyrics, the page fetches them once
and works out the line itself. The server counts a page that wants lyrics as asking for them,
which already makes the app load them. The text is a part of the page beside the card, placed
by `base.css` and open to themes.

**Tech stack:** Rust, egui/eframe 0.31.1, plain HTML, CSS and JavaScript; the existing crates
only.

**Spec:** `docs/superpowers/specs/2027-01-01-overlay-lyrics-design.md`

| Task | What | Commit |
|---|---|---|
| 1 | The server tells the lyrics to the page | `feat(overlay): tell the page the lyrics it asks for` |
| 2 | The page and the themes show them | `feat(overlay): show the line being sung above the card` |
| 3 | The switch, the addresses and the docs | `feat(settings): switch on lyrics for the overlay` |
| 4 | Trial of the whole | fixes only |

One after the other: each uses what the one before made.

## Global Constraints

- No new crate, no new feature of an existing one.
- Without the switch and without an option in the address, nothing changes: no lyrics are
  asked for, and the answer of `/overlay.json` only gains `"lyrics": null`.
- `/api/lyrics` and `/api/now` keep their answers byte for byte.
- Lyrics get into the page through `textContent` only.
- The card is pixel for pixel the same with and without lyrics.
- The lyrics are never wider than the card, their shadow included, except with `?show=lyrics`.
- Each theme with lyrics fits into 400 × 300 points.
- It works at 5 pictures a second with transitions and animations switched off.
- Invented song names and lines only, in tests, scenes and docs.
- English everywhere. No comment where the code says it. Signed commits, Conventional Commits,
  no mention of any tool as author.
- One build at a time on the machine, at most 28 threads.

## Review Focus

1. The song changes while its lyrics are on their way: the late answer is dropped (Task 2).
2. Oxytide restarts while the page stays open: the address follows from the content, so the
   page never keeps an older text under the same address (Task 1).
3. A jump back or forward in the song: the line follows with the next answer, and words that
   are no longer sung go dim again (Task 2).
4. A line without spaces, or longer than all its room: it is cut with "…" and never wider than
   the card (Task 2).
5. An own theme from before this change, also one with the card at the top: the card looks as
   before, and the lyrics do not cover it (Task 2).

---

### Task 1: The server tells the lyrics to the page

**Files:**
- Modify: `src/overlay.rs` (`Shared`, `Told`, `set_lyrics`, `handle`, `lyrics_answer`)
- Modify: `src/config.rs` (the setting), `src/app.rs` (`handle_overlay`)
- Test: in `src/overlay.rs`, `src/config.rs` and `src/app/pieces/words.rs`

**Interfaces, produced:**
- `/overlay.json` has `"lyrics"`: `"/page/lyrics/<number>"`, or `null` if none are wanted,
  none are known yet, or they have no lines with times.
- `GET /page/lyrics/<number>` answers what `/api/lyrics` would, or `404` for any other number.
- `Overlay::set_page_lyrics(&self, on: bool)`, called in `handle_overlay` like `set_theme`.
- `Settings::overlay_lyrics: bool`, `false` at first.

**Decisions:**
- The query decides before the setting: `lyrics=1` wants them, `lyrics=0` does not, anything
  else leaves it to `set_page_lyrics`.
- The number is a hash of the answer's text, made once in `set_lyrics` and kept in `Told`.
  It changes with the song, the lyrics and the shift, and with nothing else.
- Both ways of asking share one function that sets `lyrics_asked` and wakes the app if nobody
  had asked before. A request for `/page/lyrics/…` does not count as asking.
- The path lies under `/page/`, so the existing rules for the switch, `Host`, `Origin` and
  `Cross-Origin-Resource-Policy` hold without another line.

- [ ] **Step 1: Write the failing tests** in `src/overlay.rs`

`the_page_is_told_the_lyrics_it_wants`, with the lyrics of `lyrics_are_told_to_who_asks` and
`Features { page: true, api: false, any_origin: false }`:

```rust
let told = |query: &str| body(&get(PORT, &format!("/overlay.json{query}")))["lyrics"].clone();
assert!(told("").is_null() && told("?lyrics=0").is_null() && !o.wants_lyrics());
assert!(told("?lyrics=1").is_null() && o.wants_lyrics(), "wanted, but still loading");
o.set_lyrics(&first);
let address = told("?lyrics=1").as_str().unwrap().to_owned();
assert!(address.starts_with("/page/lyrics/") && told("").is_null());
assert_eq!(body(&get(PORT, &address))["lines"][0]["text"], "Hey you");
o.set_page_lyrics(true);
assert!(told("") == address.as_str() && told("?lyrics=0").is_null() && told("?theme=fill&lyrics=0").is_null());
```

Then, each against the address before it: another `offset_ms`, other words with a higher `rev`
and another song give a new address, and the old one answers `404`. The same lyrics told again
under another `rev` keep the address. Lyrics with only `plain` text, and `Lyrics::default()`,
give `null`. With `page: false, api: true` the address answers `404` and `/api/lyrics` `200`.

`a_page_without_lyrics_asks_for_none`: after `/overlay.json` and `/overlay.json?lyrics=0`,
`wants_lyrics()` is `false`, and a request for `/page/lyrics/1` leaves it so.

Add `/overlay.json?lyrics=1` and `/page/lyrics/1` to `of_the_page` in
`other_websites_cannot_embed_what_belongs_to_the_page`.

- [ ] **Step 2: Write the failing tests** of the app

`src/app/pieces/words.rs`, `an_overlay_with_lyrics_loads_them`, built like
`a_program_that_asks_gets_the_lyrics_without_a_view_of_them` with the window hidden, the
overlay page on, and a page that asks for `/overlay.json` by TCP: with `cfg.overlay_lyrics`
off no `LoadTrackInfo` goes out, with it on one does, and the told lyrics are those of TIDAL.
`src/config.rs`: a settings file without `overlay_lyrics` and one with
`"overlay_lyrics": null` load with `false` and lose no other setting, as in
`the_theme_of_the_overlay_costs_no_other_setting`.

- [ ] **Step 3: Run them**

Run: `cargo test --bin oxytide --locked -- overlay:: words:: config::`
Expected: the new ones fail to compile or fail for the missing field.

- [ ] **Step 4: Implement** as decided above.
- [ ] **Step 5: Run them again.** Expected: all pass, `lyrics_are_told_to_who_asks` unchanged.
- [ ] **Step 6: Commit.**

---

### Task 2: The page and the themes show them

**Files:**
- Modify: `src/overlay/page/index.html`, `base.css`, `overlay.js`
- Modify: `src/overlay/themes/sleeve.css`, `classic.css`; the other four only if the trial by
  eye asks for it
- Modify: `src/overlay.rs` (the lists of the theme check, and the scenes)

**Interfaces:**
- Consumes: `"lyrics"` of `/overlay.json`, and the answer behind it:
  `{ id, offset, lines: [{ start, end, text, words: [{ start, end, text }] }] }`.
- Produces: the parts `lyrics`, `line`, `next-line` and `sung`, the states `has-lyrics` and
  `only-lyrics`, the variables `--card-width` and `--card-height`, and the properties
  `--line-min` and `--line-lines`, which `lyrics` carries.

**The markup**, after the card:

```html
<div class="lyrics">
  <div class="line" dir="auto"></div>
  <div class="next-line" dir="auto"></div>
</div>
```

**`base.css`, the starting point** (the trial by eye may change sizes and colours):

```css
.lyrics {
  --line-min: 14;
  --line-lines: 2;
  position: fixed;
  left: 10px;
  bottom: calc(18px + var(--card-height, 0px));
  width: var(--card-width, 320px);
  padding: 4px 4px 0;
  overflow: hidden; /* a shadow past the edge would widen a picture that is cut to what is there */
  font: 700 20px/25px Onest, sans-serif;
  color: #fff;
  opacity: 0;
  transition: opacity 0.5s;
}
```

- `.line` has dim words, and `.sung` white ones. Text has a dark edge and shadow.
- `.next-line` is 600 13px/20px on one line, cut with "…". It keeps its height when empty, so
  the line above does not jump when it comes.
- `.shown.has-lyrics .lyrics` is opaque.
- `.only-lyrics .card` is `display: none`. `.only-lyrics .lyrics` stands 10 points from the
  left, right and bottom edge, centred, with the line at 30px/37px, the next line at
  16px/24px, a fixed height for two lines and the next, and the ground `rgb(0 0 0 / 0.004)`.
  That ground cannot be seen and keeps the size of a picture that is cut to what is there, as
  in Outline.
- Sleeve: 14px/17px, `--line-min: 11`, `--line-lines: 4`, no next line. Classic: the font of
  its card.

**`overlay.js`, decisions:**
- `?show=lyrics` sets `only-lyrics` and asks with `lyrics=1`, whatever `?lyrics` says, and
  without `wave=1`. Otherwise `lyrics=0` or `lyrics=1` of the page's address is passed on, and
  nothing else is.
- The card never waits for lyrics: `show()` starts the fetch and goes on. One fetch at a time,
  given up after `PATIENCE`. If it failed, the next answer tries again.
- What arrives counts only if its address is still the one told last and its `id` is the song
  in the card. The lines go when the song changes and when the told address is `null`.
- The time is `place + offset`. The line is the last one with `start <= time`, and shows if it
  has text. The next line is the first one with text after that, if it starts within 5 seconds.
- A word is `sung` from its `start`. A line without words with times is split at its spaces,
  and all its words are `sung`.
- After each `draw()` while music plays, one timer draws again at the next moment at which
  something changes: a word, a line, or a next line that is due. It replaces the one before.
  `DRAW_EVERY` stays.
- The parts are written only when the line changes. In between only the class `sung` changes.
- `fitTitle` gives its measuring and cutting to
  `fit(box, text, put, { least, lines, wrapsFirst })`, which both use. `put(text)` fills the
  box with the text or its beginning and "…". The title shrinks first and then wraps, as now. A
  line wraps first, then shrinks, then is cut. For a line, `put` makes one `span` for each
  word, so a shortened line keeps the numbers of its words.
- A `ResizeObserver` on the card sets `--card-width` and `--card-height` in points of the
  page, so that they are right with `?scale` too, and fits the line again. Fonts that arrive
  late fit it again too.

- [ ] **Step 1: Extend the lists** in `src/overlay.rs`: `PARTS` with `lyrics`, `line`,
  `next-line` and `sung`; `STATES` with `has-lyrics` and `only-lyrics`; `PROPERTIES` with
  `line-min` and `line-lines`; `is_variable` with `card-width` and `card-height`. Run
  `cargo test --bin oxytide --locked overlay::`. Expected: pass.
- [ ] **Step 2: Give the scenes lyrics.** `serves_scenes_to_look_at` calls `set_lyrics` for its
  songs, and gets these scenes: times for words; times for lines only; a line that needs three
  lines; a line without spaces; Arabic; letters the fonts lack; a break with the next line due;
  a break with nothing due; lyrics without times. In two more the song runs on
  (`since: Some(now)`) for 60 seconds of invented lines with words 0.2 to 0.6 seconds long, and
  a request to the test's own port jumps it back by 20 seconds.
- [ ] **Step 3: Take the pictures before the change**: all six themes in all old scenes, at
  400 × 300, from the commit before this task. They prove that the cards stay the same.
- [ ] **Step 4: Write the page and the themes.**
- [ ] **Step 5: Check in a headless Chromium**, with a script that ends within a minute. It
  reads the page through DevTools, and each line below is a check with a result, not a look:

| Case | Expected |
|---|---|
| no option, switch off | no request for lyrics, no `has-lyrics`, pictures equal to Step 3 |
| `?lyrics=1`, all themes | the area of the card equals Step 3 pixel for pixel |
| all themes and scenes, cut to what is there | right and bottom edge as without lyrics, no wider, all within 400 × 300 |
| words with times, 20 samples a second | each word turns `sung` at most 60 ms after its start |
| a jump back | within 1.2 s the earlier line, later words dim |
| the song changes while the answer hangs for 2 s | never a line of the song before |
| a line without spaces, one that is too long | ends with "…", not wider than the card |
| `<img src=x onerror=…>` as a line | stands there as text |
| `?show=lyrics` at 400, 800 and 1920 points | no card, centred, no request for a waveform |
| `?scale=1.5`, `?hide=3`, a pause | size right, both go, both go |
| an own theme with the card at the top | card as before, not covered |
| transitions and animations off, 5 pictures a second | the same lines and words |

- [ ] **Step 6: Look at the pictures**: all six themes on a dark, a bright and a busy ground.
  Dim and sung words have to be told apart and read on all three.
- [ ] **Step 7: Run** `cargo test --bin oxytide --locked overlay::`, then **commit**.

---

### Task 3: The switch, the addresses and the docs

**Files:**
- Modify: `src/app/overlay_look.rs` (the switch in *Look*), `src/app/settings_view.rs`
  (addresses, "How to use it")
- Modify: `API.md` (Overlay themes, Overlay API)
- Test: in `src/app/overlay_look.rs`

**Interfaces, consumed:** `Settings::overlay_lyrics`; the names from Task 2.

**Texts:**
- Switch **Lyrics**, between the theme and the theme files: "The line being sung above the
  card, for songs whose lyrics have times. With the lyrics from LRCLIB on, the songs you play
  are sent to lrclib.net while an overlay is open."
- Address **Lyrics only**, below **Overlay**: `http://127.0.0.1:<port>/?show=lyrics`.
- In "How to use it", after `?hide=30`: "?lyrics=1 or ?lyrics=0 for lyrics in this source only
  or not in it, ?show=lyrics for the lyrics without the card."

- [ ] **Step 1: Write the failing tests.** `the_overlay_can_show_lyrics`: a click on the switch
  turns `cfg.overlay_lyrics` on, and another one off. `the_lyrics_have_an_address`: the row
  copies `http://127.0.0.1:<port>/?show=lyrics`, and is there only with the overlay page on.
  The help names `?lyrics=` and `?show=lyrics`. `the_section_fits_into_a_small_window` covers
  the new rows.
- [ ] **Step 2: Run** `cargo test --bin oxytide --locked overlay_look`. Expected: they fail.
- [ ] **Step 3: Implement.** Expected: they pass.
- [ ] **Step 4: API.md.** The parts, states, variables and properties of Task 2 go into the
  tables. A short section "Lyrics" says what shows when, gives the options of the address, and
  has an example that `unpromised()` accepts and a test reads from the file: the lyrics below a
  card that stands at the top. "Overlay API" names `/page/lyrics/…` and the field. "Keep
  everything inside the card" gets the exception. The chapter on LRCLIB names the overlay
  beside the programs that ask for lyrics.
- [ ] **Step 5: Run** the tests of `overlay`, then **commit**.

---

### Task 4: Trial of the whole

- [ ] The whole suite, the build without default features, clippy with `-D warnings`.
- [ ] A final review of the branch, with the Review Focus above.
- [ ] Load, one minute each at 5 and at 60 pictures a second: the page with lyrics compared
  with the one without, and Oxytide answering both. Expected at 5 pictures a second: at most
  one percentage point of a core more.
- [ ] A test version with sound and the real recorder, for the user to look at.
- [ ] The branch goes up, the Nix check runs on GitHub, and the pull request is opened.
