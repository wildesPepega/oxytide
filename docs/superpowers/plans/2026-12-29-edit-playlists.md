# Editing playlists: implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task by task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Songs, selections and whole lists go into new or existing playlists,
own playlists can be reordered, and removing and moving can be undone.

**Architecture:** `src/tidal.rs` gets one function per kind of change, each
naming the entries of a playlist by their ids. `src/net.rs` runs them in a line of
their own. `src/app/playlist_edit.rs` holds what the app does with them,
including the undo, `src/app/selection.rs` the selection and its bar, and
`src/app/playlist_drag.rs` the dragging. Code that the list of the queue already
has for dragging is shared, not copied.

**Tech stack:** Rust, egui/eframe 0.31.1, the existing crates only.

**Spec:** `docs/superpowers/specs/2026-12-29-edit-playlists-design.md`

| Task | What | Commit |
|---|---|---|
| 1 | Requests and their line | `feat(playlists): change several songs of a playlist at once` |
| 2 | Adding, new playlists, length | `feat(playlists): add songs and whole lists to new playlists` |
| 3 | Undo of a removal | `feat(playlists): undo a removal` |
| 4 | Selection | `feat(playlists): select several songs of a list` |
| 5 | Moving songs, README | `feat(playlists): put songs in another order` |

One after the other, in this order.

## Global Constraints

- No new crate, no new feature of an existing one.
- English in code, comments, tests, docs and commit messages. No comment where
  the code says it.
- Conventional Commits, signed, one per task. The implementer never pushes.
- Builds and tests run through `~/.cache/scratch/nd.sh` in this worktree. The
  whole check is `~/.cache/scratch/suite.sh <worktree>` (tests, a check without
  default features, clippy with `-D warnings`). `nix flake check -L` runs after
  the last task.
- Implementers never use the user's account, `~/.config/oxytide` or a running
  Oxytide, and never contact TIDAL. Live runs use `OXYTIDE_DEMO=1` in a
  headless sway.
- Every test is seen failing before the code that makes it pass.
- Everything that can be clicked has an id made from its content, never from
  its place in the frame.
- Movement runs on time, and nothing asks for frames while the window rests.
- `f32::clamp` panics when the lower limit is above the upper one.
- Every change of a playlist goes through `App::send_change`, or answers that
  are older than the change would undo it on the page.
- Texts, word for word: "New playlist…", "Add to playlist", "Select", "Select
  songs", "3 selected", "3 selected, 1 not shown", "Play next", "Add to queue",
  "Remove", "Move to the top", "Move to the end", "Undo", and the messages in
  the two tables of the spec.

## Review Focus

1. The same song twice in a playlist: selecting, removing, moving and putting
   back have to hit the right copy.
2. TIDAL still shows the old list after a change, for seconds or longer.
3. The list changes on another device between the change and its undo, or while
   a song is dragged or selected.
4. Several changes in quick succession, a sign-out in the middle, a refusal
   (403, 429) after the first 50 songs.
5. A playlist of 5000 songs: drawing, selecting all and dragging must not be
   felt.

---

### Task 1: Requests and their line

**Files:**
- Modify: `src/tidal.rs` (`add_tracks`, `add_to_playlist`,
  `remove_from_playlist`, `find_item`), `src/net.rs` (`Cmd`, `Ev`, `is_change`,
  `worker`, `create_filled_playlist`), `src/download/mod.rs` (`take_out`,
  `drop_entry`), `src/app/refresh.rs` (`send_change`, `removed_here`),
  `src/app.rs` (callers), `src/demo.rs`

**Interfaces, produced:**

```rust
type ItemId = Arc<str>;
/// Without an `item_id`, which the liked songs do not have, it stands for the song wherever it is.
struct Entry { track_id: u64, item_id: Option<ItemId> }
struct Song { id: u64, is_video: bool }
struct RemovedSong { entry: Entry, is_video: bool, date_added: Option<String> }
/// Songs that go back in together. `None`: to the end.
struct PutBack { before: Option<Entry>, songs: Vec<RemovedSong> }

Cmd::AddToPlaylist { uuid, title, songs: Vec<Song> }
Cmd::ImportCreate { title, songs: Vec<Song> }
Cmd::RemoveFromPlaylist { uuid, title, entries: Vec<Entry>, order: Vec<ItemId> }
Cmd::MoveInPlaylist { uuid, title, entries: Vec<Entry>, before: Option<Entry>, order: Vec<ItemId> }
Cmd::PutBack { uuid, title, runs: Vec<PutBack>, order: Vec<ItemId> }
Cmd::UncacheSongs { uuid, entries: Vec<Entry> }   // was UncacheSong

Ev::Removed { uuid, title, entries: Vec<Entry>, number }
Ev::Moved { uuid, title, number }
Ev::PutBack { uuid, ids: Vec<(ItemId, ItemId)>, number }   // old and new
Ev::Settled { uuid }
```

`order` holds the ids of the page as it was before the change.

**Decisions:**
- Changes go to `/v2/playlists/{uuid}/relationships/items`: POST for up to 50
  songs, DELETE for up to 50 entries, PATCH for up to 20. An entry is named by
  its id, which v1 gives as `itemUuid`.
- TIDAL answers which songs it skipped because they were there already and which
  it no longer has. Both are counted for the message.
- Videos are sent as videos, or TIDAL does not find them.
- `put_back` sends the dates the songs had. TIDAL gives them new ids; the client
  remembers old id and new id until sign-out, so that a change made with an old
  one still hits the song.
- `src/own_changes.rs` remembers per playlist the orders from before the own
  changes and the one after the last of them. A list with one of the earlier
  orders is old and is shown in the current one. Any other list counts as it
  is. This lasts ten minutes after the last change; then the list is looked at
  once more. Ids that were removed never come back.
- If songs that were just added are missing in a list, it is read again every
  250 ms for at most 5 s.
- The line is one task with an unbounded channel. `AddToPlaylist`,
  `RemoveFromPlaylist`, `MoveInPlaylist`, `PutBack`, `EditPlaylist`,
  `DeletePlaylist` and `CreatePlaylist` run there. Each is dropped if its number
  is below `signed_out` when its turn comes. A panic in one of them is told, and
  the next one runs.
- After a change the songs and the list of playlists are read again and sent
  with the number of the command. This is left out if another change of the same
  playlist waits in the line.
- `Ev::Removed` and `Ev::Moved` replace the `Ev::Info` of these two. Until task
  3 the app shows their message without a button.
- The worker of the demo mode answers all of them, so that they can be tried
  there.

- [ ] **Step 1: Failing tests** for the requests, with a stand-in server that
  has the limits of TIDAL and can go on showing an old list: songs in parts,
  songs that are there or gone, the same song three times, a block of 45 moved
  in order, runs put back next to each other, a video, and quick changes in a
  row compared with a model.
- [ ] **Step 2: Failing tests** in `net.rs`:
  - `a_song_starts_while_an_album_is_added`: as the test that exists for
    `ImportCreate`.
  - `changes_of_playlists_keep_their_order`.
  - `a_sign_out_drops_the_changes_that_wait`.
  - `the_playlist_is_read_once_after_three_changes`.
  - `a_change_that_breaks_does_not_keep_back_the_others`.
  - `each_message_of_adding`: the table of the spec, row by row.
- [ ] **Step 3:** Run them. Expected: they fail.
- [ ] **Step 4:** Implement, with the callers changed so that the app behaves
  as before.
- [ ] **Step 5:** `suite.sh`. Expected: green.
- [ ] **Step 6:** Commit.

---

### Task 2: Adding, new playlists, length

**Files:**
- Create: `src/app/playlist_edit.rs`
- Modify: `src/app.rs` (`Dialog`, `dialog_ui`, `TrackAction`, `PlAction`,
  `track_menu`, `playlist_menu` and its callers, `use_tracks`,
  `open_playlist_view`), `src/app/save_queue.rs`, `src/model.rs`,
  `src/app/pieces/{library,text_nav,wall,queue_menu,more,mod}.rs`,
  `src/app/way_out.rs`, `src/app/pieces/own_colors.rs`

**Interfaces, produced:**

```rust
enum Into { New(String), Existing { uuid: String, title: String } }
enum Songs { These(Vec<Song>), Of(Playlist) }
Dialog::NewWith { text: String, songs: Songs }      // also takes the place of SaveQueue's sending
TrackAction::AddToNewPlaylist
PlAction::{AddTo(Into), AddToNew}
fn add_to_playlist_menu(ui, playlists: &[Playlist], without: Option<&str>) -> Option<Chosen>
enum Chosen { New, Existing { uuid: String, title: String } }
App::add_songs(&mut self, songs: Vec<Song>, into: Into)
fn total_length(seconds: u64) -> String             // model.rs
```

**Decisions:**
- `add_to_playlist_menu` is the only place that draws this submenu. The list
  scrolls below 320 points as today; "New playlist…" does not scroll away.
- `add_songs` drops repeated songs and sends `ImportCreate` for a new playlist
  and `AddToPlaylist` for an existing one. Offline it says why and sends
  nothing. The menu entry stays.
- `PlAction::AddTo` goes through `with_tracks_of`, like `Queue`. `PlAction` is
  no longer `Copy`.
- For a whole list, "New playlist…" opens the dialog at once with the name of
  the list in the field, selected. The songs are loaded after "Create".
- Lengths round to the nearest minute, never below one: "1 min", "48 min",
  "1 h", "1 h 52 min", "26 h 5 min".

- [ ] **Step 1: Failing tests:**
  - `a_new_playlist_starts_with_the_song`: from the menu of a row, of the queue
    and of the "…" of the player. The command has the name and the song.
  - `a_whole_album_goes_into_a_playlist`: with known songs, and with songs that
    arrive later. A song that is on it twice is sent once.
  - `a_playlist_is_not_offered_itself`.
  - `without_own_playlists_there_is_still_a_new_one`.
  - `a_name_is_needed` and `escape_creates_nothing`.
  - `offline_nothing_is_sent`, for a song, a list and a new playlist.
  - `the_page_says_how_long_it_lasts`: whole, filtered, loading, empty; and a
    table for `total_length` with 0, 29, 90, 3569, 3600, 6720 and 93 900
    seconds: "1 min", "1 min", "2 min", "59 min", "1 h", "1 h 52 min",
    "26 h 5 min".
- [ ] **Step 2:** Run them. Expected: they fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `suite.sh`, and pictures of the submenu and the head of the
  page in Flood, Glass and Board at 1440x900 and 480x300. Expected: green, and
  nothing is cut off.
- [ ] **Step 5:** Commit.

---

### Task 3: Undo of a removal

**Files:**
- Modify: `src/app/playlist_edit.rs`, `src/app.rs` (`toast_undoes`,
  `status_toast`, `shortcuts`, `remove_from_open_playlist`,
  `handle_net_events`), `src/app/refresh.rs`, `src/app/settings_view.rs`
  (`shortcuts_page`)

**Interfaces, produced:**

```rust
/// What the button of a message takes back.
enum Undo { Queue(u64), Playlist(u64) }              // App::toast_undoes: Option<Undo>
struct PlaylistStep { number: u64, uuid: String, title: String, change: Change }
enum Change {
    /// Lowest place first; `runs` name the songs around them as they are after the removal.
    Removed { songs: Vec<(usize, Track)>, runs: Vec<PutBack> },
    Moved { entry: Entry, before: Option<Entry> },   // the way back; a move keeps the ids
}
App::remove_from_playlist(&mut self, places: &[usize])   // of the open playlist
App::undo_playlist(&mut self) -> bool
```

**Decisions:**
- The step is kept when the removal is sent and offered when `Ev::Removed`
  arrives for it. One that fails or is no longer the newest offers nothing.
- Sending any change of a playlist drops the step and the button of its
  message.
- With more than 50 runs no step is kept.
- `undo_playlist` puts the songs into the open page at once if it is still that
  playlist, then sends `Cmd::PutBack`. The rows keep their old ids until
  `Ev::PutBack` brings the new ones; what else holds an old id (the step, the
  selection) takes the new one over as well. Downloads and cache follow with the
  list that is read afterwards.
- `order` is taken from the page before it is changed.
- Offline, "Undo" says why, and the step stays until its message goes.
- Ctrl+Z asks for the step of the message shown, then for the queue. The page
  of shortcuts says "Undo a change of the queue or of a playlist".
- A sign-out drops the step.

- [ ] **Step 1: Failing tests:**
  - `a_removed_song_comes_back`: from the menu, by the button and by Ctrl+Z. The
    page has the old order, and the command names the song that followed.
  - `each_place_is_found_again`: a table of removals of one, of neighbours, of
    scattered songs, of the last one, of the second copy of a song, of all.
    `runs` played against a model of the list give the list from before.
  - `random_removals_are_undone`: 300 runs with a seed against that model.
  - `the_button_waits_for_tidal` and `a_refusal_offers_nothing`.
  - `another_change_takes_the_button_away`.
  - `without_the_message_ctrl_z_belongs_to_the_queue`.
  - `the_page_may_be_another_one`: undone while an album is open. The album
    stays as it is.
  - `more_than_fifty_places_have_no_button`.
  - `signing_out_forgets_it`.
- [ ] **Step 2:** Run them. Expected: they fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `suite.sh`. Expected: green.
- [ ] **Step 5:** Commit.

---

### Task 4: Selection

**Files:**
- Create: `src/app/selection.rs`
- Modify: `src/app.rs` (`open_playlist_view`, `list_toolbar`, `track_row`,
  `text_row`, `cover_row`, `TrackCtx`, `queue_insert`, `shortcuts`),
  `src/app/refresh.rs` (a list that is replaced), `src/app/settings_view.rs`
  (`shortcuts_page`)

**Interfaces, produced:**

```rust
enum RowKey { Entry(ItemId), Copy { track_id: u64, nth: usize } }
struct Selection { uuid: String, picked: HashSet<RowKey>, last: Option<RowKey> }
TrackCtx::is_picked: Option<bool>                    // `None`: no selection
App::queue_next(&mut self, tracks: Vec<Track>)       // one step to undo; `queue_insert` uses it
App::selected(&self) -> Vec<(usize, Track)>          // in the order of the sorting, also what the filter hides
App::end_selection(&mut self) -> bool
```

**Decisions:**
- A row is known by the id of its entry. Lists without such ids (albums, mixes,
  liked songs) use the id of the song and the count `open_playlist_view` already
  keeps. Sorting leaves copies of a song in their order, so that is the same in
  every sorting.
- The bar takes its room below the toolbar. Once that place is scrolled out of
  view it is drawn at the top of the visible part, after the rows, on
  `panel_solid`, so that clicks on it reach no row.
- In windows too narrow for one line its buttons wrap. Below 40 % of the height
  of the window it does not stick, or it would hide the list.
- "Add to queue" uses `queue_all`, "Play next" `queue_next`, "Add to playlist"
  `add_to_playlist_menu`, "Remove" `remove_from_playlist`.
- With an empty queue, "Play next" plays the songs.
- Escape order: an open menu, a drag, the selection, then what it closes today.
- Shift+click without a last row picks that row.
- Selecting and scrolling allocate nothing per row beyond today.

- [ ] **Step 1: Failing tests:**
  - `a_click_picks_and_plays_nothing`, in both kinds of rows. A click on an
    artist's name picks too, a click on the heart likes.
  - `ctrl_and_shift_start_a_selection`, and a range upwards, downwards and in a
    sorted list.
  - `the_second_copy_of_a_song_is_its_own`.
  - `all_and_none`: the box and Ctrl+A with a filter. Ctrl+A in the filter's
    field belongs to the field.
  - `hidden_songs_stay_picked`: the text of the bar, and an action uses them.
  - `each_action_uses_the_shown_order`: a table of the four actions in a sorted
    list. Afterwards the selection is over.
  - `play_next_is_one_step`: with shuffle off and on and in a jam. One Ctrl+Z
    takes all of them out.
  - `only_own_playlists_remove`.
  - `what_is_gone_leaves_the_selection`: the list arrives changed.
  - `leaving_the_page_ends_it`, and `escape_ends_only_the_selection`.
  - `the_bar_stays_in_view`: scrolled down, a click on it reaches no row. At
    480x300 the list can still be used.
  - `five_thousand_songs_are_selected_at_once`: `allocations()` of a frame at
    rest within 10 % of one without a selection.
- [ ] **Step 2:** Run them. Expected: they fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `suite.sh`, and pictures of the bar at the top and scrolled,
  in Flood, Glass and Board, at 1440x900, 760x440 and 480x300. Expected: green,
  and picked rows can be told from the song that plays.
- [ ] **Step 5:** Commit.

---

### Task 5: Moving songs, README

**Files:**
- Create: `src/app/playlist_drag.rs`
- Modify: `src/app/pieces/queue.rs` (what both lists need becomes visible to
  `app`), `src/app.rs` (`open_playlist_view`, `track_row`, `track_menu`,
  `TrackAction`), `src/app/between_rows.rs`, `src/app/playlist_edit.rs`,
  `README.md`

**Interfaces, produced:**
- `App::move_in_playlist(&mut self, from: usize, to: usize)`: places on the
  page. Keeps `Change::Moved` and sends `Cmd::MoveInPlaylist` with one entry and
  the `order` from before.
- `TrackAction::MoveInPlaylist { from: usize, to: usize }`
- `TrackCtx::can_move: bool`
- `struct SongDrag { uuid: String, from: usize, tracks: Arc<Vec<Track>>, … }`

**Decisions:**
- Finding the gap, drawing the line and scrolling at the edges are the
  functions of `pieces/queue.rs`. The behaviour of the queue does not change,
  and its tests stay as they are.
- The drag ends without a move when the songs of the page are no longer the
  same, on Escape, or when something covers the page.
- The handle lies between the text and the heart. Its room is kept in every row
  that can be moved, so that no text moves under the mouse.
- While a song is dragged there are no buttons for transitions between the
  rows.
- A press becomes a drag beyond egui's `max_click_dist`. With `any_touches`
  only the handle drags.
- `Ev::Moved` offers the undo as `Ev::Removed` does.

- [ ] **Step 1: Failing tests:**
  - `a_song_is_dragged_to_another_place`: up, down, to both ends, in both kinds
    of rows. The page has the new order at once, and the command names the song
    that follows.
  - `a_click_still_plays`, `escape_leaves_the_song`,
    `a_list_that_changes_ends_the_drag`.
  - `a_move_is_undone`: by the button and by Ctrl+Z, with two copies of a song.
  - `the_menu_moves_to_the_top_and_to_the_end`, and neither is offered where the
    song already is.
  - `nothing_moves_where_it_must_not`: a table of filter, sorting, selection,
    offline, an album, a playlist of someone else, the liked songs.
  - `a_finger_scrolls_and_the_handle_drags`.
  - `the_page_scrolls_at_its_edges`.
  - `transitions_stay_with_their_songs`: moved away and back, the transition
    made by hand is used again.
  - `a_drag_at_rest_draws_nothing_anew`.
- [ ] **Step 2:** Run them. Expected: they fail.
- [ ] **Step 3:** Implement. README: one point under "Listening" for selecting,
  moving, undoing and adding to new playlists, and Ctrl+A, Ctrl+click and
  Shift+click in the table of keys.
- [ ] **Step 4:** `suite.sh`, `nix flake check -L`, and pictures of a drag in
  Flood, Glass and Board. Expected: green.
- [ ] **Step 5:** Commit.

---

## After the tasks

1. Review of the whole branch by a fresh reviewer, one round of fixes.
2. A run against the real TIDAL, only with the user's permission: make a playlist
   for it, add, skip, move up and down, remove several, put back, and delete it.
   Every step is compared with what TIDAL then has.
3. The CPU use of a page at rest with 5000 songs, against `main`.
4. A test version for the user, with a copy of their settings that is deleted
   afterwards. The pull request is opened after it.
