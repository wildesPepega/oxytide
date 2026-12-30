# Six small faults: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task by task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Six known faults are gone, each with a test that fails without its fix.

**Architecture:** Every fix goes where the fault is. No new module. The shield of the
queue's menu becomes one for all right-click menus and moves next to them.

**Tech stack:** Rust, egui/eframe 0.31.1; the existing crates only.

**Spec:** `docs/superpowers/specs/2026-12-30-small-faults-design.md`

| Task | What | Commits |
|---|---|---|
| 1 | Sound and streams (1 and 3) | `fix(audio): let the end of a pause fade out`, `fix(stream): stop asking behind the end of a file` |
| 2 | Playing and menus (2 and 4) | `fix(player): keep the last song and its place without a connection`, `fix(ui): a click beside a menu only closes it` |
| 3 | Closing and signing out (5 and 6) | `fix(net): wait for likes and saved lists when the app closes`, `fix(net): keep nothing of the old account after signing out` |

One after the other.

## Global Constraints

- No new crate, no new feature of an existing one, no new kind of request to TIDAL.
- Nothing is allocated, freed or locked in the output callback.
- English in code, comments, tests, docs and commit messages. No comment where the code
  says it.
- Conventional Commits, signed, one per fault. The implementer never pushes.
- Builds and tests run through `~/.cache/scratch/nd.sh` in this worktree. The whole check
  is `~/.cache/scratch/suite.sh <worktree>`. `nix flake check -L` runs after the last task.
- Implementers never use the user's account, `~/.config/oxytide` or a running Oxytide, and
  never contact TIDAL. Servers in tests are local.
- Every test is seen failing before the code that makes it pass, except those marked "as
  before", which guard what must not change.
- Texts, word for word: "Can't go on with “…”: the connection is gone. Press Play to try
  again."

## Review Focus

1. Pause and Play in quick succession, a seek in a pause, a new song in a pause, and a
   planned start (`ResumeAt`) while the limiter still empties itself.
2. A song that waits although the connection is there, or that is asked for again and again
   by itself. A jam must stay as it is.
3. A press whose release never comes, a second finger, or a menu that closes by itself in
   the same frame: the next click must not be lost.
4. Closing the app that now takes 3 seconds without a reason.
5. The next account that loses its own answers because they are taken for old ones.

---

### Task 1: Sound and streams

**Files:**
- Modify: `src/audio/output.rs` (`Mixer`), `src/audio/stream.rs` (`fetch_file`)

**Interfaces:**
- `Mixer::held_back: u32`: frames that the limiter may still hold. It is `HELD_BACK`
  whenever a frame went through at a `pause_gain` above 0.
- `HUSH_FRAMES` keeps its value.

- [ ] **Step 1: tests for the pause** in `output.rs`, at 44.1, 48, 96 and 384 kHz:
  `a_pause_fades_to_its_end` (a tone at 0.3; from the pause on, the envelope of each
  millisecond never rises, and no step between two frames is larger than the tone's own
  largest step plus `PAUSE_RAMP`), `nothing_of_the_pause_is_left_for_play` (after a pause
  longer than the fade, the first frames after Play start at 0),
  `the_limiter_takes_no_song` (the frames taken from the deck stop with the fade and go on
  with the next one), `a_closed_gate_fades_to_its_end`.
- [ ] **Step 2: see them fail, then write it.** While `held_back` runs down, `frame` passes
  `[0.0; 2]` through `eq.process` and touches no deck and no overlap.
  `a_new_deck_in_a_pause_is_not_touched` asks for bare silence today. It then asks that
  nothing of the new deck is heard or taken; what the limiter holds of the old one may
  still come out.
- [ ] **Step 3: tests for the stream** in `stream.rs`, with a server that answers as told:
  `a_file_shorter_than_said_ends` (416 with `Content-Range: bytes */N`; with a header that
  is missing or odd; the reader reads to the end and gets no error),
  `an_answer_without_bytes_is_a_failure` (206 with an empty body: at most `RETRIES + 1`
  requests, then the reader gets the error), `a_song_not_wanted_asks_nothing_more` (the
  reader is dropped; the count of requests stands still after that), and as before
  `a_seek_behind_the_end_reads_nothing`.
- [ ] **Step 4: see them fail, then write it.**
- [ ] **Step 5:** `suite.sh`, two commits.

### Task 2: Playing and menus

**Files:**
- Modify: `src/app.rs` (`begin`, `load_current`, `playback_failed`, `raw_input_hook`),
  `src/app/pieces/queue_menu.rs`, `src/app/pieces/more.rs`

**Interfaces:**
- `begin` sets `resume` for every song of the last session, at 0 where there is no place to
  go on from.
- `App::shield_menu(&mut self, ctx: &egui::Context, input: &mut RawInput)` in `more.rs`, in
  place of `shield_queue_menu`. What it does with the wheel stays with the covers of the
  queue.

- [ ] **Step 1: tests for the song**: `the_last_song_waits_without_a_connection` (known to
  be offline and not yet known; with a place and without; the queue has a downloaded song
  behind it: song, place, `last_track` and `last_position` stay, and the message comes),
  `play_goes_on_once_the_connection_is_back`,
  `next_goes_to_a_downloaded_song`, `similar_songs_do_not_start_by_themselves`, and as
  before `a_song_picked_offline_goes_on_to_a_downloaded_one`,
  `a_downloaded_last_song_plays_at_its_place`, `a_jam_goes_on_without_the_song`.
- [ ] **Step 2: see them fail, then write it.** A song with a `start_seek` counts like one
  with `interrupted`, in `load_current` and in `playback_failed`. Look at every other place
  that reads `resume`: 0 is now a value it can have after a start.
- [ ] **Step 3: tests for the menus**: `a_click_beside_a_menu_only_closes_it` (a song in a
  list in both kinds of rows, a playlist in the library as text, tile and on the wall, a
  card; in Glass, Flood and Board; nothing plays or opens, and the next click works),
  `a_right_click_beside_a_menu_opens_the_other`, `a_click_in_the_menu_works` (entry and
  submenu), `a_release_that_never_comes_costs_no_click`. The tests of the queue's menu stay
  as they are.
- [ ] **Step 4: see them fail, then write it.**
- [ ] **Step 5:** `suite.sh`, two commits.

### Task 3: Closing and signing out

**Files:**
- Modify: `src/net.rs` (`Cmd`, `Net::send`, `worker`, `read_only`, `load_home`,
  `load_artist`), `src/tidal.rs` (`refresh`), `src/app.rs` (`logout`, `handle_net_events`)

**Interfaces:**
- `Cmd::is_waited_for(&self) -> bool` in place of `changes_playlists`: the changes of
  playlists, `SetLiked` and `SetSaved`.
- `read_only` gets the number of the last numbered command before it and `signed_out`, and
  is over by the rule that `read_list` uses.

- [ ] **Step 1: tests for closing** in `net.rs`: `closing_waits_for_a_like` and
  `closing_waits_for_a_saved_album` (three in a row, slow server: all of them arrive),
  `reading_the_likes_again_is_not_waited_for` (a refused like), and as before
  `closing_waits_for_changes_and_not_for_the_reading_after_them`.
- [ ] **Step 2: see them fail, then write it.** The `Wait` of a like ends with the answer to
  the change. The message in the log no longer speaks of playlists only.
- [ ] **Step 3: tests for signing out**: in `net.rs`
  `what_was_asked_before_signing_out_is_dropped` (Home, listening activity and the page of
  an artist, with an answer that comes after the sign-out: no event and no file),
  `the_next_account_gets_its_answers` (sign out, sign in, the same three); in `tidal.rs`
  `an_old_renewal_does_not_replace_a_new_sign_in`; in `app.rs`
  `signing_out_forgets_what_the_account_did` (listening activity, import, recent searches;
  a late `Ev::Home`, `Ev::Rewind` and `Ev::ImportStart` change nothing).
- [ ] **Step 4: see them fail, then write it.** `refresh` compares the refresh token in use
  with the one it sent.
- [ ] **Step 5:** `suite.sh`, two commits.

---

## After the tasks

- Final review of the whole branch, then `nix flake check -L`.
- The pause as it comes out of the program, recorded from a null sink of its own, against
  `main`: no click.
- A test version for the user, with a copy of their settings.
- The pull request names the six faults and what was checked.
