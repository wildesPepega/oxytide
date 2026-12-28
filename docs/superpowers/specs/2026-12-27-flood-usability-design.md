# Flood: seeking, mixes and a title that makes room

Date: 2026-12-27 · Status: approved

This adds to `2026-12-23-design-themes-design.md`. Where the two differ, this
file is the newer one. It covers five changes that came out of using Flood:

1. Seeking works from anywhere in the lower part, and a thin line shows where.
2. "Mixes" is an entry in the list on the left.
3. The big title becomes small while a list is scrolled.
4. A button opens the full-screen player.
5. The drawer with all the lyrics is called "Full lyrics".

## What stays as it is

Glass, Board, the colour themes and every theme file that exists today look and
behave as before, with three exceptions that are wanted:

- Where a theme already says `drag = "seek"`, a drag that starts on the title, on
  an artist or on the note of a jam now seeks. Before, it did nothing. Board is
  the only shipped theme besides Flood that has such an area.
- Each page keeps its own place. Before, Home, playlists and albums shared one, so
  a list could open in its middle because the one before was scrolled.
- When the window gets higher while a page is at its end, the last row stays at
  the lower edge at once and not one frame later.

Everything new in the theme format is something a file has to ask for. A file
that does not ask gets nothing new: no entry, no line, no button, no changed
menu.

## 1. Seeking

### Drags that start on a link

Today a drag only starts when the mouse button goes down on a spot where
nothing but the area itself listens. The title listens for clicks over its
whole width, so in Flood more than half of the lower part does not seek.

New rule: a drag in an area with `drag = "seek"` starts when the area is what
would be dragged and the click would go to the area itself or to a link of the
song. Links of the song are what the elements `title`, `artist` and `status`
draw: the title, each artist, the note of a jam.

- A click without movement does what it did: the title opens the album, an
  artist opens the artist, the note opens the jam. The song only moves once the
  pointer has left the place of the press by more than egui's click distance.
  From then on egui no longer counts the press as a click.
- A right click on the title still opens the menu of the song. Only the left
  button seeks.
- Buttons do not start a seek. A press that slips off a button does nothing,
  as today. The volume slider keeps its own drag.

Alternative: start a drag wherever the area would be dragged, whatever the
click goes to. That is one line less, but a slip on "Next" would then move the
song.

To know what a link is, Oxytide remembers where `title`, `artist` and `status`
were drawn in the last frame. A press on something inside one of these counts.

### The line

`seek` gets an option:

```toml
[main.seek]
style = "line"      # "bar" is the default: the classic bar with its two times
```

A wrong word is refused like every other one:
`line 71: "lines" is not a value of "style", use "bar" or "line"`.

Alternative: a new element. The line does what `seek` does, so one element
with two looks is less to learn and cannot be drawn twice by accident.

How the line is built:

- It runs across the whole window, from the left edge to the right, whatever
  padding is around its area. The area only gives the height and the place
  from top to bottom. Reason: in Flood the whole width of the window is the
  whole song. The front of the flood and a drag both use that measure, and the
  line has to agree with them.
- Its area is 24 points high by itself. The line lies 7 points below the top
  of the area. The time under the pointer stands below it, in 11 points.
- The line is 1 point thick, in the text colour at 35 %. The part that has
  been played, from the left edge to the place in the song, is 2 points thick
  in the full text colour.
- The whole area, across the whole window, takes clicks and drags. That is as
  high as the click area of the classic bar plus 4 points.

The line asks for no frames. It is drawn again when something else is.

### What the line shows

| When | What is drawn |
|---|---|
| No song | Nothing, and nothing can be clicked. |
| A song whose length is not known yet, or one that has ended | The thin line only. No played part, no handle, no time, no click. |
| A song plays or is paused, the pointer is somewhere else | The thin line and the played part. |
| The pointer is over the line, or anywhere in the area around it that says `drag = "seek"` (in Flood: the whole lower part) | In addition a handle: a filled circle, 5 points in radius, where the played part ends. And a mark at the place of the pointer: a tick 9 points high through the line, with the time of that place below it, such as `2:41`. |
| A drag | The handle has a radius of 7 points and sits at the new place. The mark and its time are gone. The element `time` already shows the new place. |

In a view with a flood the played part ends where the front crosses the line,
and the handle sits there. The front has waves, so this place moves a little
with them. With Motion on Calm the front is straight, and the handle stands
still. Without a flood the played part ends at the place in the song.

The flood swaps the two colours left of the front. The handle lies half on
each side, so one half of it is light and the other dark. That is wanted: it
shows that the front goes through it.

The time below the mark is centred on the pointer and stays at least 8 points
away from the edges of the window.

### Clicks, drags and cursors

- A click on the line jumps to that place when the button is let go. It does
  not open the full-screen player. It jumps however long the button was held.
- A right click on the line opens the menu of the song, as beside it.
- A click on a free spot beside the line still does what the area says. In
  Flood it opens the full-screen player.
- A drag that starts on the line takes the place under the pointer: the handle
  jumps there and follows. A drag that starts anywhere else in the lower part
  moves the song from where it is, as today. The width of the window is the
  whole song in both.
- As before, the song jumps when the button is let go, Escape ends a drag
  without a jump, and a new song ends a drag.
- Over the line, and during every drag in a view that has a line, the pointer
  is the arrow to both sides. Over a free spot it stays the hand, because a
  click there opens something. Over the title and the artists it stays the
  hand too.
- In a drawing with a line, a title with `size = "fit"` is not underlined under
  the pointer, because that would look like a second seek line.
- Arrow keys seek as before. The line does not take the keyboard focus.
- In a jam the line follows the same rule as the classic bar: who may seek
  there may seek here.

The handle and the mark appear and go without a transition, so nothing has to
be timed.

### In Flood

```toml
[main.foot]
rows = ["22vh", "24", "48"]
layout = """
title  title  title title
seek   seek   seek  seek
artist status time  controls
"""

[main.seek]
style = "line"
```

The title row goes from `25vh` to `22vh`, so that the lower part is no higher
than it was (198 + 24 against 225 at 900 points) and the page loses nothing.
The price: where the height limits the title, its letters are about 12 %
smaller.

The narrow drawings of Flood use the same lower part, so they have the line
too. In a low window the line keeps its 24 points. The title gives way first,
as it does today.

## 2. Mixes

### The entry

`show` of a `nav` with `style = "text"` knows a new word, `"mixes"`. Entries
stand in the order of the list, so Flood writes:

```toml
show = ["home", "search", "playlists", "mixes", "settings", "library"]
```

A `nav` without `show` keeps the five entries it had. `"mixes"` only appears
where a file names it. Otherwise every existing theme with a text list would
get a new entry.

The entry costs one row of 36 points, which the list of playlists below it
gives up.

### The wall

"Mixes" opens the wall of covers that "Playlists" opens, with other content:

- The tiles are the mixes that Home shows: every section of Home whose entries
  are mixes, in the order of Home. Today these are "Mixes for you" and "Your
  listening history". One grid, no headings between them, each mix once.
- The title of the wall is "Mixes".
- Of the buttons in its head only "Close" is left. "New playlist" and "Import"
  make playlists, and a mix cannot be made by hand. "Downloaded only" is left
  out because a mix changes from day to day.
- A tile does what the card of the same mix does on Home: a click opens it,
  the button on it plays it, the right mouse button opens its menu.
- With the pointer on a tile, the title shows the name of the mix. TIDAL gives
  no number of songs for it, so the artists' place shows its description, as
  Home does.

The entry of the wall that is open is heavier, and only that one. While the
wall of mixes is open, "Playlists" is as light as "Home".

Switching: a click on the other entry changes what the open wall shows, at
once and without closing it. A click on the entry of the wall that is open
closes it, as today. Each of the two walls remembers how far it was scrolled.

### When there is nothing to show

Mixes that are known are always shown, also offline and also while a new list
loads. Oxytide keeps the last answer on disk, so this is the normal case. The
wall says why only when it knows of none:

| State | Text |
|---|---|
| The answer has not come yet | "Loading mixes…" with the spinner |
| It failed and Oxytide is offline | "Mixes need a connection." |
| It failed otherwise | "The mixes could not be loaded." with a button "Try again" |
| TIDAL sent none | "No mixes yet. TIDAL makes them from what you listen to." |

Today the app never learns that loading Home failed. The network side only
writes it to the log. It now reports it, and the app remembers the last
result. "Try again" asks once more.

Signed out, the main view is not drawn at all, so there is nothing to decide.

### Where a drawing leaves it out

Opening a mix stays possible in every theme, because Home lists the mixes as
before. The wall of mixes is something a theme offers by naming `"mixes"`.

If a theme names it in one drawing but the drawing that is shown has no such
entry, "Mixes" is in the settings menu, below "Playlists". The same holds
while the detail view covers the list. In Flood the list goes below 640 points
of width. A theme that names `"mixes"` nowhere has no such
menu entry, so the menus of Glass and Board do not change.

## 3. A title that makes room

### In the theme file

A group in `[main]` can say how high its rows are while the page is scrolled:

```toml
[main.foot]
rows          = ["22vh", "24", "48"]
rows_scrolled = ["7vh",  "24", "48"]
```

At 1440 × 900 the title row goes from 198 to 63 points. The page gets 135
points, which is about three rows of a list. At 860 × 640 it gets 96 points.

The title has a padding of 1vh at its top, so that a row of the list that is cut
off does not end right above the small letters. With 6vh and no padding the
letters are as large and the page gets 9 points more, but only about 7 points lie
between the two.

Rules:

- As many entries as `rows`. Otherwise:
  `"rows_scrolled" has 2 entries, "rows" has 3`. Without `rows` in the same
  section: `"rows_scrolled" needs "rows" in the same section`.
- A row that changes needs a size in points, `vw` or `vh` in both lists, or a
  `clamp` of such sizes. `fr`, `auto` and `%` depend on what is around, and
  then nobody could say what the row gives up. Otherwise:
  `"rows_scrolled" changes row 1, which needs a size in points, "vw" or "vh" in both lists`.
- A row never grows by it. Where the scrolled size is the larger one at the
  size of the window, the row keeps its own.
- A row can shrink to 0. The gap beside its group stays, or the page would get
  more room than the rows give up, and a list could jump back from its end.
- The checks that the page and the play button have room also run with the
  scrolled rows. A problem that only shows there is reported with the same
  words, at the entry of `rows_scrolled`.
- In `[main]` itself, in `[[main.narrow]]`, in the section of an element and
  in a group of `[detail]` the key is a warning:
  `"rows_scrolled" does nothing in [detail.foot]`. Only groups of `[main]`
  have it, and only `[main]` has a page.
- An older version of Oxytide warns about the unknown key and keeps the large
  title.

Alternatives: a key on the element (`size_scrolled` on the title) cannot work,
because a fitted text is as large as its row, so the row has to change. A
plain yes or no cannot say how small. Reading a second layout for the scrolled
state would allow more, but it doubles what an author has to keep in step.

The name of the key is not reserved as the name of an area. A file that has an
area of that name today keeps working.

The group should lie below the page. Then the page keeps its upper edge and
only its lower edge moves. Above the page the list would move with the group.
API.md says so. The reader of theme files does not check it.

### What counts as scrolled

The scroll area of the page counts. That is the same one for Home, a
playlist, an album, an artist and the results of a search. While the wall of
covers is open, the scroll area of its tiles counts instead. Menus, the list
of playlists on the left, the queue and drawers do not count.

- The title becomes small when the area is scrolled by more than 24 points.
- It becomes large again when the area is less than 1 point from its top.
- In between it stays what it is. So nothing flickers at a threshold, and a
  list that rests 10 points below its top does not change anything.
- Each page keeps its own place, in every design: Home, each playlist, album,
  artist, import and year, and each search with each of its tabs. One that is
  opened for the first time starts at its top and has the large title. One that
  comes back where it was scrolled gets the small one.
- A list that is loaded anew keeps its place. One that has to be loaded from the
  network again when it comes back starts at its top.

Short lists: the title only becomes small if the area could still be scrolled
by at least 24 points afterwards. If the list would fit once the title is
small, it would jump back to its top and the title would grow again. Such a
list keeps the large title and scrolls as today. In Flood the test is exact.
In a theme where the rows of the group do not all go to the page, it errs on
the side of the large title.

### The glide

The rows glide from one size to the other in 0.25 seconds, eased at both ends.
The glide runs on time: a window that draws 30 times a second is done as soon
as one that draws 144 times. Frames are asked for only while it moves. A
window that nobody sees jumps to the end.

A glide that is turned around continues from where it is.

With Motion on Calm it glides too. Calm stops what moves with the music. This
is a change of the layout, like the wall of covers, and that one flows in Calm
as well.

The list does not jump: the page keeps its upper edge, and the scroll position
is not touched. The row under the pointer stays under it. The end of a list is
the one case where rows move: the last row stays at the lower edge of the page
and goes down with it.

### The text during the glide

Laying out a fitted text in a new size costs between 4 and 19 milliseconds
above 100 points, and the glide would need about thirty sizes. So during the
glide no text is laid out in a new size:

- While the rows move, every fitted text is drawn in the size it has at rest,
  scaled down to the room it has now. The scaling works on the finished
  letters, so nothing is laid out and nothing new goes into the font texture.
- When the glide has ended at the small size, the text is fitted to its room
  once, in the usual steps of 4 points. The jump from the scaled text to the
  fitted one is less than one step.
- On the way back the size at rest is fitted first and then scaled. Its
  letters are usually still in the texture.

The rule "at most two pairs of font and size above 100 points" stays as it is.
A fitted text in a row that changes counts once, because its two sizes are
never on the screen together. In a normal window the small title is below 100
points anyway. Only in a window higher than about 2000 points is the small
size a large one too, and there the return to the top can cost one slow frame.

What is scaled is the text, not its room: a long title that its width keeps low
only starts to shrink when the row is as low as the title. Where a drawing had to
be made smaller for a low window, the same is done with the drawing at rest, so
the text is right there too.

The title keeps its click, its right click and its drag in every size.

## 4. A button for the full-screen player

`buttons` of `controls` knows a new word, `"detail"`, after the word of
`click = "detail"`.

- Icon: the two arrows that point outwards, the same as on the cover and in
  the "…" menu. In a `controls` of the detail view the arrows point inwards
  and the button closes the view.
- Tooltip: "Full-screen player (F)", in the detail view "Minimize (Esc)".
- It does what the key F does, and like the key it does nothing without a song.

Only Flood gets it, as the last button of `[main.controls]`, right of the
queue. The column of the controls grows by the width of one button, from
`clamp(200, 52vw, 415)` to `clamp(200, 52vw, 457)`, so the volume slider is as
long as before.

In a row that is too narrow, buttons go into the "…" menu from the end. This
one is the last, so it goes first, and stands there as "Full-screen player".
In a detail view the entry is called "Minimize".

The button must not cost another one its place. Where a click on an area opens
the full-screen player anyway, as in Flood, and the others fit without it, it
is left out and there is no "…" for it. So all nine show from 782 points of
width, the eight others from 701 points as before, and below that the "…" menu
has this one too. Without such an area it always goes into the menu.

A theme without the button gets no new entry in its "…" menu. That menu lists
the buttons a theme left out. This one is not counted among them, because the
menu already has "Full-screen player" where a view has no other way in. The
entry is never there twice.

## 5. "Full lyrics"

In a view with `levels` there are two things with lyrics: the level "Lyrics",
which shows the line that is sung, and the drawer with the whole text. The
drawer was called "Text". It is now "Full lyrics", everywhere the name is
shown:

- the first button of `tabs`,
- the entry in the "…" menu where a drawing has no `tabs`,
- API.md and the older spec.

A view without `levels` keeps "Lyrics", as before.

The switch gets wider by the longer word. In the wide drawing of Flood's
detail view the names have the rest of the row, and they give that up. Below
900 points the drawing has no `tabs` and the name is an entry of the menu,
which is 210 points wide.

## What changes outside Flood

- Board: a drag that starts on its title or artist seeks.
- All themes: nothing else. The tests that hold Glass in place stay as they
  are and stay green.

## How to build it

Six steps, each one green by itself:

1. Drags that start on a link.
2. The line: the option of `seek`, the element, Flood's lower part.
3. `rows_scrolled`: reading and checking, and the two sizes of a drawing.
4. The glide: what counts as scrolled, the rows, the text, Flood.
5. Mixes: the word, the wall, the states, the settings menu.
6. The button and the new name.

Another branch, `feat/queue-level`, is merged first. It changes what the queue
button does in Flood. The two meet in `carry_out` and `Want`, in the queue
button of `piece_controls`, in `button_entry` and `more_entries`, in the list
`FUNCTIONS` of the tests, in tests that name the drawer "Text", and in the
tables of API.md and of the older spec. The plan names each place.
