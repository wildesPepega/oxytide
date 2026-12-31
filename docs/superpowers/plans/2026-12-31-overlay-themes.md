# Overlay themes: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task by task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The stream overlay gets a new look with the waveform of the song, and its look
becomes a CSS file that anyone can change.

**Architecture:** One fixed page (`src/overlay/page/`) is dressed by a theme: a CSS file from
the binary or from `themes/overlay/`. The server in `src/overlay.rs` gives the page
everything itself: theme, fonts, covers, colours, waveform. `src/overlay/looks.rs` reads and
checks the theme files when a page asks, so no frame of the app is needed. The app only tells
the server what it knows, as it does for lyrics.

**Tech stack:** Rust, egui/eframe 0.31.1, plain HTML, CSS and JavaScript; the existing crates
only.

**Spec:** `docs/superpowers/specs/2026-12-31-overlay-themes-design.md`

| Task | What | Commit |
|---|---|---|
| 1 | Covers, colours and audio values | `feat(overlay): tell the colours of the covers and the audio values` |
| 2 | Theme files: read, check, serve | `feat(overlay): read themes from CSS files` |
| 3 | The waveform for the overlay | `feat(overlay): tell the waveform while an overlay asks for it` |
| 4 | The new page and the six themes | `feat(overlay): a new look with the waveform, and five more` |
| 5 | Settings and documentation | `feat(settings): choose and copy the theme of the overlay` |
| 6 | Trial of the whole | fixes only |

One after the other: all of them change `src/overlay.rs`. Until Task 4 the old page stays in
use, so the app works after every commit.

## Global Constraints

- No new crate, no new feature of an existing one. No new requests to TIDAL: the overlay only
  causes loads the timeline already knows, and the download of the next cover.
- A theme can neither run code nor reach the network. A request can never read a file outside
  the overlay folder, except through a theme file that is itself a link.
- A folder that does not answer (a network drive) may cost the overlay its changes, never its
  answers, and never a frame of the app. No file is read while a lock is held.
- `/api/now` keeps every field and its meaning. It gains only `quality`.
- English in code, comments, tests, docs and commit messages. No comment where the code says it.
- Conventional Commits, signed, one per task. The implementer never pushes. No mention of any
  AI tool anywhere.
- Builds and tests run through `~/.cache/scratch/nd.sh` in this worktree, one at a time. The
  whole check is `~/.cache/scratch/suite.sh <worktree>`; read what stands after `== summary`.
  `nix flake check -L` runs after the last task.
- Implementers never use the user's account, `~/.config/oxytide` or a running Oxytide, and never
  contact TIDAL. Tests of the server use ports below 32768 that no other test has.
- Every test is seen failing before the code that makes it pass.
- Texts, word for word: "Look", "Theme", "Waveform", "Fill", "Handover", "Outline", "Sleeve",
  "Classic", "Theme files", "Copy this theme", "Reload", "Open folder", "Next".

## Review Focus

1. A recording that runs for hours: Oxytide is closed and started again, the theme file is
   saved in two steps, breaks, or disappears. The card comes back and never flashes in another
   look, without anyone reloading the page.
2. A song without a cover, without a length, without a next song, with an empty title, or with
   Japanese, Arabic or emoji in it. The card keeps its size and shows no broken picture.
3. The overlay asks all day while the music is paused or Oxytide is hidden. The app must not
   stay awake for it, and must not load the same waveform again and again.
4. `?theme=` from a stranger on the network, with thousands of names, `..`, `%2e`, colons or
   very long ones. Nothing is read outside the folder and nothing grows in memory.
5. The song changes while its cover or its waveform is under way. Colours, cover and waveform
   of the old song never stand under the title of the new one.

---

### Task 1: Covers, colours and audio values

**Files:**
- Create: `src/overlay/colors.rs`
- Modify: `src/overlay.rs`, `src/app.rs` (`handle_overlay`), `src/theme/read.rs` (`DEFAULT_DUO`
  becomes `pub`), `API.md` (`quality` in `/api/now`)

**Interfaces:**
- `pub struct Colors { pub dark, pub deep, pub mid, pub light, pub soft, pub mute: Color32 }`,
  `Colors::of(duo: Duo) -> Self`, `Colors::of_cover(file: &[u8]) -> Self` (a grey or
  unreadable cover gives `Colors::of(DEFAULT_DUO)`), `Colors::json(&self) -> Value` with
  `"#rrggbb"` for each name.
- `pub struct Quality { pub bits: Option<u32>, pub rate: Option<u32> }`, given to
  `Overlay::set` as another argument.
- `/overlay.json`: as `/api/now`, and `colors` in `track` and `next` (`null` until that cover is
  there). `/page/cover/<song id>`: the cover of the current or the next song, else `404`.
- `Shared::page_asked: Option<Instant>`, set by `/overlay.json`.

**Decisions:**
- `soft` is `light` moved a quarter of the way to `dark`, `mute` halfway, `deep` is `dark` moved a
  tenth of the way to `light`. Each is then moved back only as far as its contrast needs: 4.5
  for `soft` on `dark` and `light` on `deep`, 3 for `mute` on `dark`.
- `Shared::cover` becomes a list of at most two covers by address: current and next. The cover
  that was next stays when its song begins. The next one is only fetched while `page_asked` is
  less than 10 s ago.
- A cover that Oxytide has on its disk is taken from there. One that could not be fetched is
  tried again after 10 s, then after twice the wait each time, up to 10 minutes, as long as its
  song is still current or next. One fetch at a time for each address.
- `quality` holds the values of the song that plays. Between two songs both are `null`, never
  those of the song before.
- `/page/…` belongs to the feature `page`, as `/overlay.json` does. Both and `/theme/…` are sent
  with `Cross-Origin-Resource-Policy: same-origin`, unless any website may read the API.

- [ ] **Step 1: Write the failing tests.** In `colors.rs`:
  `every_colour_can_be_read_on_its_ground` (the 500 random covers of the test in
  `src/theme/color.rs` around line 576, and `DEFAULT_DUO`: `contrast(soft, dark) >= 4.5`,
  `contrast(light, deep) >= 4.5`, `contrast(mute, dark) >= 3.0`),
  `a_grey_cover_gets_the_colours_of_flood`, `a_file_that_is_no_picture_gets_them_too`. In
  `overlay.rs`, with a local server for the pictures instead of TIDAL:
  `the_page_gets_the_covers_of_both_songs` (bytes and `colors` of both, `404` for a third id),
  `the_next_cover_is_fetched_only_for_a_page` (only `/api/now` asked: the server saw one request),
  `a_cover_that_failed_is_tried_again` (first answer `500`, then the picture; the clock is moved,
  not waited for), `the_next_cover_is_kept_when_its_song_begins` (no second request),
  `the_audio_values_are_told` (`{"bits":24,"rate":96000}`, and `null` for unknown),
  `colours_are_no_part_of_the_api` (`/api/now` has no `colors`). In `app.rs`:
  `the_overlay_never_tells_the_audio_values_of_the_song_before`.
- [ ] **Step 2: Run them.** `~/.cache/scratch/nd.sh cargo test overlay`. Expected: they do not
  compile, or fail for the missing fields.
- [ ] **Step 3: Implement** the interfaces above. The picture is decoded and measured in the
  thread that fetched it, before the lock is taken.
- [ ] **Step 4: Run them again,** then the whole check. Expected: everything passes.
- [ ] **Step 5: Document** `quality` in API.md under `/api/now`, and commit.

### Task 2: Theme files

**Files:**
- Create: `src/overlay/looks.rs`, `src/overlay/check.rs`, `src/overlay/themes/waveform.css`
  (from `~/.cache/scratch/overlay-look/spike/theme/`; Task 4 finishes it)
- Modify: `src/overlay.rs`, `src/config.rs`, `src/theme/files.rs` (`Stamp`, `is_valid`, `id_for`
  and `misnamed` become `pub(crate)` where needed)

**Interfaces:**
- `check::check(css: &str) -> Result<(), Problem>` with `Problem { pub line: usize, pub text: String }`
  (`crate::theme::reader::Problem` if it fits).
- `Settings::overlay_theme: String`, default empty. Empty or `builtin:waveform` is Waveform, the
  others are `builtin:fill`, `builtin:handover`, `builtin:outline`, `builtin:sleeve`,
  `builtin:classic`. Everything else is the name of an own file.
- `pub const BUILTIN: &[(&str, &str, &str)]`: id, name, CSS.
- `Looks::new(dir: PathBuf) -> Arc<Looks>`, shared by the server and the settings:
  - `pick(self: &Arc<Self>, asked: Option<&str>, chosen: &str) -> Option<(String, u64)>`: the id and
    the version of the theme for a page, `None` while that is not known. An own theme without a good
    version is `builtin:waveform`. It looks at the file at most every 800 ms, so that a page that asks
    once a second never skips a look.
  - `text(self: &Arc<Self>, id: &str) -> Option<String>`: the text of a theme or an imported file.
    Empty if there is no good version, `None` while it is not known.
  - `read_folder(self: &Arc<Self>)`: on a thread of its own, one at a time.
  - `listed(&self) -> Option<Vec<(String, Option<Problem>)>>`: all own files, sorted, at most 100, with
    what is wrong with them now. `None` until the folder has been read.
  - `copy(self: &Arc<Self>, id: &str)`, `create_folder(self: &Arc<Self>)`, on that thread too, and
    `news(&self) -> Option<News>` with
    `News::Copied(Result<String, String>)` and `News::Created(Result<(), String>)`.
- `Overlay::set_theme(&self, id: &str)`, and `Overlay::looks(&self) -> &Arc<Looks>`.
- `/overlay.json?theme=<name>`: the answer has `"theme": "/theme/<version>/<id>.css"`, or `null`
  while it is not known which theme to show.
  `/theme/<id>.css`: the text, `404` while it is not known. `/theme/<file name>`: a font or picture
  of the folder. Both with or without the version in front of the name.

**Decisions:**
- `?theme=fill` means the own file `fill.css` if there is one, else the built-in one. A name that is
  neither, or no valid one, means the theme of the settings.
- The version is a hash of the text and of a number that **Reload** raises, so changed fonts and
  pictures are loaded again too. It is the same after a restart of Oxytide. It stands in the path,
  because a browser keeps a picture for as long as its address is the same.
- **Reload** is one job that reads all files that pages have asked for and then raises the number. A
  file that was written less than 2 s before is read later and raises it again if its text differs.
- If one request is looking at the folder, others answer at once with what is known. Only if
  nothing is known yet do they wait, at most one second.
- A new version counts when it was the same at two looks in a row, as for the app's themes: a file
  that is just being saved can be empty for a moment. The very first look counts at once if the file
  was not written within the last 2 s.
- Themes that have been read once are remembered, at most 100, and apart from them at most 100 names
  without a file.
- A panic in the thread that reads the folder costs only the job it happened in.
- `check` knows comments, strings with escapes, `url(` without quotes, and the three kinds of
  brackets. It names the line where the open one begins: `line 12: this "{" is never closed`, and
  the same for `"("`, `"["`, `this comment` and `this string`. A string ends at the end of its
  line, so one without its closing quote there is a fault of that line. It also reports an
  `@import` of another address where a browser would follow it, and nothing else.
- Copies are named like those of the app's themes: `waveform-copy.css`, `waveform-copy-2.css`.
  A broken or lost file is copied in its last good version.
- Fonts and pictures: `.ttf`, `.otf`, `.woff2`, `.png`, `.jpg`, `.webp`, a plain name without `/`,
  `\`, `:` or a dot at the start, `%20` and the like decoded once. Up to 10 MB, no link out of the
  folder, no pipe.

- [ ] **Step 1: Write the failing tests.** `check.rs`: a table of texts with the expected line, or
  none: each open bracket, an open comment, an open string, `"}"` in a string and in a comment,
  `url(a'b)`, `\"`, `\` at the end of a line, nested rules, an empty file, a file with `\r\n`.
  `looks.rs`: `a_saved_change_is_seen`, `the_last_good_version_stays_while_a_file_is_broken_or_gone`,
  `a_file_broken_from_the_start_shows_waveform`, `a_file_that_comes_back_is_used_again`,
  `an_own_file_goes_before_the_built_in_one_of_its_name`, `a_copy_gets_a_new_name_each_time`,
  `a_copy_of_a_broken_file_is_its_last_good_version`, `too_large_or_no_text_is_reported`,
  `a_linked_theme_works`, `many_names_do_not_stay_in_memory`,
  `a_folder_that_hangs_costs_no_answer` (a lock in the test stands in for the folder).
  `overlay.rs`: `two_pages_can_have_different_themes`,
  `only_plain_files_of_the_folder_are_served` (`..`, `%2e%2e%2f`, `/`, `\`, `.toml`, a link out, a
  pipe, 10 MB and one byte: all `404`; a font and a picture: `200` with their type),
  `nothing_of_the_page_is_there_when_it_is_off`. `config.rs`: an old file without the field, and one
  with a value of another type, keep all other settings.
- [ ] **Step 2: Run them.** `~/.cache/scratch/nd.sh cargo test overlay`. Expected: FAIL.
- [ ] **Step 3: Implement** the interfaces above.
- [ ] **Step 4: Run them again,** then the whole check. Expected: everything passes.
- [ ] **Step 5: Commit.**

### Task 3: The waveform for the overlay

**Files:**
- Modify: `src/overlay.rs`, `src/app/pieces/waveforms.rs`, `src/timeline.rs` (only if the height
  of a bar has to be shared), `src/app.rs` (`handle_overlay`)

**Interfaces:**
- `/overlay.json?wave=1`: `track` has `"wave"`: 240 whole numbers from 0 to 100, or `null` until
  the whole waveform is there. Without `wave=1`, or with the page switched off, the key is missing.
- `Overlay::wants_wave(&self) -> bool`: such a request came in the last 10 s. The first one wakes
  the app, as `/api/lyrics` does.
- `Overlay::set_wave(&self, song: u64, wave: impl FnOnce() -> Vec<u8>)`: called only once for each
  waveform.
- In `waveforms.rs`: `fn is_for_overlay(&self, song: u64) -> bool`: `overlay.wants_wave()`, the
  setting `whole_waveform` is on, and the quality is not `Low` or the song is downloaded.

**Decisions:**
- The heights are those of the timeline: the level of each of the 240 parts, times the gain of the
  song (`Wave::goal`), at most 1.
- `is_for_overlay` counts for the current and the next song only, not for those in the row of the
  queue level.
- `is_waveform_needed`, `may_fetch_waveforms` and the onsets for LRCLIB keep the meaning they
  have without the overlay. The overlay is asked beside them, song by song, in `wants_waveform`,
  in the early return of `load_waveforms` and where `next_waveform` decides `has_enough` and
  `may_fetch`. Otherwise it would switch on loads with Data saver.
- A waveform that is there for another reason is told, whatever the settings are.

- [ ] **Step 1: Write the failing tests** in `waveforms.rs`, with the helpers there and
  `Overlay::ask_for_wave(ago: Duration)` for tests:
  `an_overlay_that_asks_gets_the_waveforms_of_this_song_and_the_next` (the detail view is closed;
  `asked` gives 2, then 3), `the_same_with_the_window_hidden`, `nobody_asks_nothing_is_loaded` (11 s
  after the last request), `the_overlay_loads_nothing_with_the_setting_off`,
  `with_data_saver_the_overlay_gets_only_downloaded_songs` (with `word_lyrics` off and on),
  `lyrics_still_load_with_data_saver_beside_an_overlay`,
  `a_waveform_that_is_there_is_told_in_any_case`, `a_waveform_is_worked_out_once`. In `overlay.rs`:
  `the_wave_of_another_song_is_not_told`, `the_wave_is_told_only_to_who_asks`.
- [ ] **Step 2: Run them.** `~/.cache/scratch/nd.sh cargo test wave`. Expected: FAIL.
- [ ] **Step 3: Implement** the interfaces above.
- [ ] **Step 4: Run them again,** then the whole check. Expected: everything passes, and no
  existing test of `waveforms.rs` had to change.
- [ ] **Step 5: Commit.**

### Task 4: The new page and the six themes

**Files:**
- Create: `src/overlay/page/index.html`, `base.css`, `overlay.js` there;
  `src/overlay/themes/{fill,handover,outline,sleeve,classic}.css`
- Modify: `src/overlay/themes/waveform.css`, `src/overlay.rs`
- Delete: `src/overlay.html`

**Interfaces:**
- Consumes `theme`, `colors`, `quality`, `wave` and `/page/cover/<id>` from Tasks 1 to 3.
- Parts, `body` classes, variables and properties exactly as in the tables of the spec. API.md
  promises them, so nothing else is visible to a theme.
- `/page/base.css`, `/page/overlay.js`, `/page/Onest-Regular.ttf`, `/page/Onest-SemiBold.ttf`,
  `/page/Onest-Bold.ttf`, `/page/Unbounded-Bold.ttf`.

**Decisions:**
- The trial in `~/.cache/scratch/overlay-look/spike` shows the approved looks
  (`~/.cache/scratch/overlay-look/approved.png`). Its CSS is the start; its script is not, it was only made for pictures.
- Faults of the trial to be fixed: `Outline` cuts the next song off without "…"; the frame of
  `Sleeve` has a notch in the corner where it turns, and `Sleeve` and `Handover` change their
  height with and without audio values.
- Header of the page:
  `Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'`.
  So the page has no `onerror="…"` and no script of its own in it.
- The script asks once a second and draws `--progress` and the time 4 times a second. It has no
  `requestAnimationFrame`. It writes to the page only what has changed.
- A new theme is put beside the old one as a second `<link>`; the old one goes when the new one
  has loaded, and stays if it cannot be loaded. After a theme or its fonts have loaded, the title is
  fitted again.
- Cover, colours and waveform change together with the title. Until the cover of a new song is
  there, the card has the colours of Flood and an empty place in `--deep` for the cover.
- `?scale` (0.4 to 4) is `zoom` on the root. `?bar=0` hides `.progress`. `?hide=30` as now.
- When Oxytide does not answer, the card fades out. The page keeps asking and comes back by itself.
- `Classic` rebuilds the card of today, the font list included, and takes no colours from the cover.

- [ ] **Step 1: Write the failing tests** in `overlay.rs`: `the_page_and_its_files_are_served` (type of
  each, the policy word for word, no `http://` or `https://` in page, script or styles, no `<script>`
  without `src`, no `on…=`), and for all of `BUILTIN` `the_built_in_themes_keep_to_what_is_promised`:
  `check` finds nothing, every `var(--…)` and every class is one of the spec, no `@import`, no
  `url(` but `data:`. The list of the spec stands once in the test.
- [ ] **Step 2: Run them.** Expected: FAIL.
- [ ] **Step 3: Write the page, the script and the themes.**
- [ ] **Step 4: Make scenes to look at.** An ignored test `serves_scenes_to_look_at` in `overlay.rs`
  serves the real page on ports 27240 and up until it is stopped, without the network, with
  covers drawn in the test and invented songs: usual; long title and artists; Japanese, Arabic and
  emoji; no next song; no waveform; no audio values; no cover; a grey cover; at 0 % and at 100 %.
- [ ] **Step 5: Look at them.** `~/.cache/scratch/overlay-look/shoot.sh` takes pictures in a
  headless Chromium: 6 themes × 10 scenes at 400 × 300 on a dark, a bright and a busy ground, then
  `?scale=0.5`, `?scale=1.5`, `?bar=0` and `?hide=2`, and once with
  `*{transition:none!important;animation:none!important}` added. Check in the pictures: nothing is
  cut off without "…", everything can be read, the card has the same size in all scenes
  (all but Classic), Classic looks like the picture of the old page. Put them on one sheet in
  `~/.cache/scratch/overlay-look/task4/` and name it in the report.
- [ ] **Step 6: Try what changes while the page is open,** with `--remote-debugging-port` or
  `--dump-dom`: the next song begins; the theme changes, breaks and is repaired; the server stops
  and comes back. No console message in any of them.
- [ ] **Step 7: Run the whole check** and commit.

### Task 5: Settings and documentation

**Files:**
- Create: `src/app/overlay_look.rs`
- Modify: `src/app/settings_view.rs` (`overlay_page`, the help of "Waveform of the whole song"),
  `src/app.rs`, `API.md`, `README.md`

**Interfaces:**
- Consumes `Looks` and `Settings::overlay_theme` from Task 2.
- `App::overlay_look_settings(&mut self, ui: &mut Ui)`, a section between "What to offer" and "Who
  may see it".

**Decisions:**
- The section is built like the one for the app's themes (`src/app/themes_ui.rs`): pills for the six
  themes and the own files, below them the faults (`my-card.css: line 12: …`), then the row
  "Theme files" with the three buttons. Shared pieces are used, not copied.
- An own file has its file name as its label. One that is broken is no pill, only a line below, and
  the one in use stays a pill.
- While the section is on the screen, `Looks::read_folder` runs every 2 seconds, so that new files
  and faults appear without a click. It is not run otherwise.
- After a copy: `Copied to waveform-copy.css`, the copy is picked and the folder opens. If something
  else was picked in the meantime, that stays.
- Help of the overlay switch: "A browser source for OBS and other streaming apps: width and height of
  your canvas. A theme with a waveform loads each song once more, about 3 MB." The help of
  "Waveform of the whole song" says that the overlay uses it too.
- `?theme=fill` joins the options under "How to use it".
- API.md: a chapter "Overlay themes" with the tables of the spec, a whole example of about 15 lines
  that is not one of the six, what happens with faults, and that "Custom CSS" of OBS written for the
  old page (`#card`, `#title`) no longer fits. The table of paths names `/overlay.json` as part of
  the page that may change.

- [ ] **Step 1: Write the failing tests** in `overlay_look.rs`:
  `a_theme_for_the_overlay_can_be_picked` (setting changed and marked as dirty, the server is told),
  `own_files_and_their_faults_are_listed`, `a_copy_is_picked_and_the_folder_opened`,
  `a_choice_made_while_copying_stays`, `the_folder_is_read_only_while_the_section_is_seen`,
  `the_section_fits_into_a_small_window`. In `overlay.rs`: `the_example_in_the_docs_works` (the CSS
  block of API.md passes the test of Task 4).
- [ ] **Step 2: Run them.** Expected: FAIL.
- [ ] **Step 3: Implement** the section and write the chapter.
- [ ] **Step 4: Look at it** with `OXYTIDE_DEMO=1` in a headless sway, in Flood, Glass and Board, at
  1440 × 900 and 700 × 500, with 0 and with 30 own files, one of them broken.
- [ ] **Step 5: Run the whole check** and commit.

### Task 6: Trial of the whole

Done by the one who leads the plan, not by an implementer.

- [ ] **Review of the whole branch** by a fresh reviewer, then one round of fixes.
- [ ] **`nix flake check -L` and the package.** Expected: "all checks passed!".
- [ ] **Load,** each for 60 seconds with the same song: CPU of the headless Chromium with the old and
  the new page, at 5 pictures a second and without a limit; CPU of Oxytide (demo, hidden window) with
  a page asking and with none. Expected: the new page costs no more than the old one, and Oxytide
  less than 0.5 % of a core more.
- [ ] **In a real recording** that crops the page: the card keeps its size through at least three
  songs. The user does this with a test version, since it needs their account.
- [ ] **Pull request**, then the Nix run on GitHub.
