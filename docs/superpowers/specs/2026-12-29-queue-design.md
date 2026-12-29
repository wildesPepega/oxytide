# The queue: kept, sortable, undoable

Status: approved in outline on 2026-12-29 (the side list, "A" below). It adds
to `2026-12-23-design-themes-design.md`, whose queue level stays as it is.

## Why

Today the queue is easy to lose and hard to change:

- After a restart only the last song and the cached list it came from return.
  Songs added by hand, the shuffled order and the order of a filtered or sorted
  list are gone.
- A click on a search result or in another list replaces the queue at once.
  "Clear" and the button on a song act at once too. Nothing can be taken back.
- Songs cannot be moved, have no menu in the queue, and the queue cannot be
  saved.
- In Flood the queue is a row of covers. The list exists only in a drawer that
  opens from the keyboard.

## Goals

1. The queue is there after a restart as it was before it.
2. A change of the queue can be undone.
3. Songs can be put in another order, in every design and in jams.
4. Every song of the queue has the menu that songs have elsewhere.
5. The queue can be saved as a playlist.

Not part of this: redo, sorting on the covers of the queue level, undo in jams,
undo for changes of playlists, a history of songs played.

## Approaches

How songs are put in another order:

- **A, chosen: a list at the side.** The list of the queue learns to move
  songs. Flood opens it with "List" beside "Clear" on the queue level. Glass
  and Board have the same list in their panel. One place to build, and easy to
  find.
- **B: lift a cover out of the row.** Closer to Flood, but dragging the row
  already moves it sideways, so this needs a long press that nobody would
  guess. Glass would need the list anyway.
- **C: menu entries only.** Too slow for more than one song.

## Kept over a restart

`queue.json` lies beside `settings.json`, private to the user like that file.
It holds a version number, the account, the songs, the shuffled order and
whether the queue was changed by hand. The place in the queue is in the
settings (`last_index`, `last_shuffle_pos`), next to the last song and the
position in it, so that a change of song does not write the whole list again.

- The app looks once a second whether the songs or their order have changed and
  then writes the file outside the main thread. On quitting it writes what is
  still missing before it ends.
- It is not in the cache folder, because *Settings → System → Cache → Clear*
  promises that nothing in there is needed.
- If the file is missing, damaged, from another account, or does not contain
  the last song, the app starts as it does today.
- If the last song is not at the kept place, the nearest one with its id
  counts. An order that is not a permutation of the songs is shuffled anew.
- Signing out deletes the file, and no write that was under way brings it back.
- A jam writes nothing. The queue from before the jam stays in the file.
- The demo mode and tests never touch the real file.

## Undo

Ctrl+Z takes back the last change of the queue, up to ten in a row:

| Change | Undone |
|---|---|
| Songs added | They leave the queue, except one that is playing |
| Songs removed, queue cleared | They are back at their places |
| Song moved | It is back at its place |
| Queue replaced by another list or song | The old queue is back, with its song at the place where it was. It plays if it played then |

The first three never interrupt the music.

A message with an "Undo" button appears for eight seconds after songs were
removed or the queue was cleared. It also appears after the queue was replaced,
but only if it had been changed by hand. Clicking through playlists would
otherwise bring a message with every click. Ctrl+Z works in both cases.

- A click on another song of the list that is the queue already is not a
  replacement and leaves nothing to undo.
- "Shuffle" on the page of a list switches shuffle on and replaces the queue.
  Undoing it brings both back.
- Songs that autoplay added at the end stay there.
- Undo ends where the order was changed in a way it does not know: switching
  shuffle, sorting in the WinAMP look, starting or leaving a jam, signing out.
- While a text field has the keyboard, Ctrl+Z belongs to the field. It does
  nothing while the settings or a dialog are open or the WinAMP look is on.
- In a jam the queue belongs to everyone: there is no undo and no such button.
- The steps hold at most 20 000 songs together. The oldest go first.

## The list

```
 Queue               Save   Clear   ✕
 NOW PLAYING
  ▣  Faded Meadow
 NEXT UP
  ▣  Electric Garden              ⠿ ✕
  ▣  Lazy Mirage                  ⠿ ✕
```

- It shows all songs that follow, not only 150, and draws only those in view.
- A song is dragged at any place of its row. The handle, which appears with the
  mouse on the row, shows that this is possible. On a touch screen only the
  handle drags, as the rest of the row scrolls the list.
- While a song is dragged, a line shows where it will go, its row is faded, and
  the list scrolls near its upper and lower edge. Escape or a queue that
  changes in the meantime ends the drag and moves nothing.
- Songs move only among those that follow the current one. With shuffle on, the
  shuffled order changes and the order of the list behind it stays.
- In a jam, moving uses the message `Move` that every version of the protocol
  knows.
- A click acts on the song the button went down on. If the next song starts in
  between and the rows move up, nothing happens. Today the wrong song plays.
- "Clear" and "Save" are there only while they can do something.

## The menu of a song

A right click on a row, or on a cover of the queue level, opens the menu that
songs have in lists, with these differences:

- "Play" goes to the song in the queue instead of starting it on its own.
- "Play next" moves it behind the current song instead of adding it again.
- "Add to queue" is "Move to the end".
- "Remove from queue" is new.

The current song keeps its usual menu. For a song that was played already,
"Play next" and "Add to queue" add it once more, as they do in other lists.

## The queue level of Flood

"List" stands left of "Clear", in the same type, and opens the list in the
drawer at the right. It is there while there is a queue, also after its last
song. The covers keep what they do with the left button and the wheel.

## Save as a playlist

"Save" asks for a name and makes a new playlist of the whole queue, with the
songs already played, in the order they play in. A song that is in the queue
twice is in the playlist once, as TIDAL skips the second. Offline the dialog
does not open, and a message says why. In a jam it saves the queue of the room
to one's own account.

## Left to the builder

The look of the line and the handle within the existing colours, and the names
of functions that no other task uses.
