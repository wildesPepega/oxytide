# Editing playlists

Status: outline approved on 2026-12-29 (the "Select" button, "A" below).

## Why

Oxytide can add one song at a time to a playlist that exists, and take one song
out. Everything else needs another TIDAL client:

- "Add to playlist" has no way to start a new playlist.
- Songs cannot be picked together, and an album cannot be added as a whole.
- "Remove from this playlist" acts at once and cannot be taken back.
- The order of a playlist cannot be changed.
- A page says "30 tracks" but not how long they last.

## Goals

1. A song, a selection of songs or a whole list goes into a new or an existing
   playlist from its menu.
2. Several songs of a list can be picked and used together.
3. Removing songs from a playlist and moving them can be undone.
4. Songs of the user's own playlists can be put in another order.
5. The page of a list says how long it lasts.

Not part of this: selecting in the search, on artist pages and in the queue,
dragging several songs at once, playlist folders, undo for added songs, undo
for liked songs.

## Approaches

How songs are picked:

- **A, chosen: a "Select" button beside "Sort".** While it is on, a click picks
  a song instead of playing it. It is easy to find, and the rows look as they
  do today until it is used.
- **B: a box in each row under the mouse.** One click less, but easy to
  overlook, and a click that misses the box plays the song.

How a removal is taken back:

- **Chosen: put the songs back in.** TIDAL is told of the removal at once and
  gets the songs again on "Undo", with the dates they had.
- **Hold the removal back until the message is gone.** Every list that arrives
  meanwhile would have to be corrected, and a crash would lose the removal.

How TIDAL is told which song is meant:

- **Chosen: the id of the entry, through the v2 API.** Every entry of a playlist
  has one, and it stays the same when the song is moved. A change cannot hit
  another song, whatever happened to the list meanwhile.
- **The place in the list, through the v1 API, as until now.** In a test with a
  real account TIDAL showed an old list for more than 20 seconds after some
  changes and accepted the next one all the same. A move worked out from that
  list moved another song.

## Adding to a playlist

"Add to playlist" starts with "New playlist…", then a line, then the user's own
playlists as today. It is in the menu of a song, in the menu of an album, a mix
or a playlist, and in the bar of a selection. A playlist does not offer itself.

"New playlist…" asks for a name in the dialog that the app has for new
playlists and creates it with the songs. For a whole list the field already has
the name of that list, and its songs are loaded first if they are not known yet,
as "Add to queue" does it.

Songs go to the end, in the order they are shown in, each song once. TIDAL
skips those that are already there. The message counts what TIDAL took:

| Taken | Message |
|---|---|
| one song | Added to “X” |
| one song, already there | Already in “X” |
| all of several | Added 12 tracks to “X” |
| some | Added 9 tracks to “X”, 3 were already in it |
| some no longer on TIDAL | Added 8 tracks to “X”, 3 were already in it, 1 is no longer on TIDAL |
| one song, no longer on TIDAL | It is no longer on TIDAL |
| none of several | All 12 tracks are already in “X” |
| TIDAL stopped half way | Added only 50 of 120 tracks to “X”: *reason* |

## Selecting

"Select" stands left of "Sort" on the page of a playlist, an album, a mix and
the liked songs. It opens a bar below the filter:

```
 ☑ 3 selected   Play next   Add to queue   Add to playlist   Remove   ✕
```

- A click on a row picks the song or lets it go. A box takes the place of the
  number, or of the cover where rows have no number. Artist names are plain text
  while the selection is on; the heart still works.
- Shift+click picks everything from the last row clicked to this one.
- Ctrl+click and Shift+click also start a selection without the button.
- The box in the bar picks all songs shown, or none. Ctrl+A picks
  all songs shown.
- ✕ and Escape end the selection. So does every action of the bar, and leaving
  the page.
- "Remove" is there only in the user's own playlists.
- The bar stays at the top of the page while the list scrolls.
- With nothing picked, the bar says "Select songs" and its actions are greyed
  out.

Actions use the order the songs are shown in. Picked songs stay picked when the
filter hides them, so that songs can be collected with several filters. The bar
then says "3 selected, 1 not shown".

A song is known by the id of its entry, so two copies of it are two songs. When
the list changes, songs that are gone leave the selection. Lists without such
ids (albums, mixes, liked songs) use the id of the song and which copy it is.

The menu of a row stays the menu of that one song.

## Undo

After TIDAL has confirmed a removal or a move, the message has the "Undo" button
the queue has, for eight seconds. Ctrl+Z does the same while the message is
there. Without such a message, Ctrl+Z belongs to the queue as today.

| Change | Message |
|---|---|
| one song removed | Removed from “X” |
| several removed | Removed 3 tracks from “X” |
| a song moved | Moved in “X” |
| put back | Back in “X” |

- Only the last change can be undone. Another change of a playlist takes the
  button away until it is confirmed itself.
- Songs return to where they were: before the song that followed them, or at
  the end if that one is gone too.
- Each place in the list costs a request. If the removed songs came from more
  than 50 separate places, the message has no button.
- What has its own copy of the list follows: downloads, the cache and the open
  page. Transitions made by hand belong to pairs of songs and stay.

## Moving songs

In the user's own playlists a song is dragged to another place, as in the queue:
a line shows where it goes, the list scrolls at its edges, and Escape lets it go
where it was. A handle appears under the mouse between the title and the heart.
With a finger only the handle drags, because the rest scrolls.

The menu of a song gets "Move to the top" and "Move to the end", for the
keyboard and for long lists.

Both need the list in its own order. With a filter, a sorting, a selection or no
connection there is no handle, no dragging and no menu entry.

The page shows the new order at once. TIDAL is told which entry moves and which
one it goes before.

## Length

"30 tracks" becomes "30 tracks · 1 h 52 min". Below an hour it is "48 min",
below a minute "1 min". With a filter it is the length of the songs shown: "4 of
30 tracks · 15 min". It is missing while the songs load.

## Requests

Changes of playlists leave the loop that also starts songs and get a line of
their own, where they run one after the other in the order they were made. A
long album no longer holds up the next song. A sign-out drops what still waits.

After a change the playlist is read again, unless another change of it is
already waiting. TIDAL can still show the old list then. For a while after an
own change the page therefore keeps the order the app knows, unless the list
names an entry the app has never seen. If TIDAL refuses, the message gives the
reason and the page returns to what TIDAL has.

Offline, all of this answers "You're offline: playlists can't be changed now".

## Checks

- Tests with the server that stands in for TIDAL, for each request and for each
  way it can fail.
- Before the pull request: a run against the real TIDAL with a playlist made for
  it and deleted afterwards. It makes many changes in quick succession and
  compares each with what TIDAL then has.
- Pictures in Flood, Glass and Board, in small and large windows.
- The CPU use of a page at rest, with and without a selection, against `main`.
