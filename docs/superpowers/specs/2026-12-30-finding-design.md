# Finding songs and lists

Status: outline approved on 2026-12-30 ("A" below).

## Why

A song plays, and there is no way from it to the playlist it was started from.
The app knows which list that is, but only uses it to mark the card. In a list
of a thousand songs, finding the one that plays means scrolling for it.

A list can be sorted, but the order is forgotten as soon as another list is
opened. It cannot be turned around, and the date a song was added, its tempo and
its key cannot be used at all, although TIDAL sends them.

## Goals

1. From the song that plays to its place in its list, in one step.
2. A list opens in the order it was last sorted in.
3. Lists can be sorted by date added, tempo and key, and in reverse.
4. Explicit songs can be told apart in a list.

Not part of this: changing the order of a playlist on TIDAL by sorting it, sorting
search results and the popular tracks of an artist, more songs per window in
Flood, and column headings.

## Approaches

- **A, chosen: the name of the list in the queue, a key and an entry in the song's
  menu.** Every design has all three without a change to its file.
- **B: a button in the player.** Easier to find. Theme files would need a new
  button, and narrow players are full already.
- **C: a click on the title goes to the list instead of the album.** It would take
  away something that was asked for and is used.

## To the song in its list

**In the queue.** Below "Now playing" stands "Playing from" and the name of the
list, which is a link. In the queue of covers (Flood's full-screen player) the same
words stand on the line of "List" and "Clear", at the left edge. They are left out
there if the line has no room for them. A long name is cut with an ellipsis.

**Key.** J, under the same conditions as L, S, R and Q. It is on the page
"Shortcuts".

**Menu.** The menu of the current song, in the player and in the queue, gets
"Show in “Evening”" above "Go to album". It is not there for an artist's popular
tracks, since "Go to artist" is.

All three do the same:

- The list opens over whatever is shown, and the page scrolls until the song is in
  the middle. If the list is open already, it only scrolls.
- A filter that hides the song is cleared. One that shows it stays.
- A song that is in the list twice is found at the copy that plays. Where TIDAL
  gives no id for the entry (liked songs, albums), it is the first copy.
- If the list is still loading, the page scrolls when the songs are there. Going to
  another page, scrolling by hand or clicking in the list before that calls it off.
- If the song is not in the list (added to the queue by hand, played by autoplay,
  or removed from the list since), the list opens and a message says "This song is
  not in “Evening”". For a list that could not be loaded completely, the message is
  "Could not find this song in “Evening”".
- For the popular tracks of an artist, the page of the artist opens.
- "Back" returns to where one was.

Without a list, for a song started from the search for example, the line and the
entry are not there, and J says "This song was not started from a list". The same
goes for a jam, whose songs come from everyone.

The name is kept with the last song, so it is there after a restart too. A playlist
that is renamed shows its new name. After the update, a list from the last session
that is neither one's own nor saved has no name yet. Until something else is played,
the app treats it as no list.

## Sorting

The menu "Sort" of a playlist, a mix, an album and the liked songs:

| Entry | Order |
|---|---|
| Original order | as TIDAL has it |
| Title, Artist, Album | A to Z |
| Length | short to long |
| Date added | newest first |
| Tempo | slow to fast |
| Key | 1A, 1B, 2A … 12B, so that neighbours go well together |

- The chosen entry has an arrow. A click on it turns the order around. "Original
  order" has no arrow and cannot be turned.
- Songs without a tempo, key or date come last in both directions, in the order of
  the list. So do songs that are equal otherwise.
- "Date added", "Tempo" and "Key" are only offered if at least one song of the list
  has it. The liked songs always offer "Date added": TIDAL sends them newest first,
  and their place is what counts.
- Each list keeps its own order, across restarts, on this computer. The liked songs
  keep theirs for each account.
- The list is played as it is shown. This now also goes for "Play" and "Add to
  queue" on the card of a list that is not open. A download, and adding the list to
  another playlist, keep the original order.
- Songs can be dragged to another place only in the original order, as today.

The settings file gets `list_orders`, a map from the list to a word such as
`"added"`, or `"-added"` for the reverse. An unknown word is the original order and
costs no other setting. A list in its original order is not in the map.

The sorted rows are kept until the songs, the filter or the order change. Today they
are sorted again in each frame, which was tolerable for an order that was soon
forgotten.

## Explicit songs

A small "E" in a rounded square follows the title of an explicit song wherever a
song has a row of its own: in lists, in the search and on the page of an artist. It
has the colour of the artist's name, and its tooltip says "Explicit". The title is
cut before the mark is. The queue and the player do not show it.

## What stays

- No crate is added, and nothing new is asked of TIDAL.
- Theme files need no change.
- With no list open and no key pressed, the window costs nothing more.

## Checks

- Tests for each way to the song in Glass, Flood and Board: another page open, the
  list open, in the full-screen player, with a filter, loading, song twice, song not
  in it, no list, a jam, after a restart.
- Tests for each order and its reverse with missing values, for the settings file
  with an unknown word, and for playing from a card.
- A test that counts how often a list is sorted while nothing changes.
- CPU while playing with 5000 songs sorted by artist, against the same list in its
  original order.
- Pictures of the queue, the queue of covers, the menu "Sort" and rows with the mark
  in Flood and Glass, at 1440x900 and 760x600.
