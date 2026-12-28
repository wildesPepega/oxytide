# New look and full theme files

Date: 2026-12-23 · Status: approved

## Why

Oxytide's look today is glass cards on a blurred cover, like many other players.
This project gives it a look that comes from the song that is playing. It also
lets a theme file describe the whole design, where today it can only set colours.

The new look ships as a theme file, and so does today's glass look. Writing both
in the format shows whether it can carry two very different designs.

## Goals

- A new main view, **Flood**, which is the default look.
- A new detail view that joins **Relief** (the cover as a moving landscape) and
  **Timeline** (the song, its lyrics and the queue on one time axis).
- One TOML file describes a complete design: arrangement, colours, type, shapes,
  spacing, motion, and what each element looks like.
- Today's look stays available as the shipped theme **Glass**.
- Colour themes made for the current format keep working unchanged.
- Saving a theme file changes the running app at once.

## Non-goals

- New visual effects from a theme file. Flood, relief and timeline are built in
  and can be adjusted; a new effect needs code in Oxytide.
- A theme editor in the app, or a gallery to download themes from.
- Word-by-word lyrics from a new source. The view can show them, but TIDAL only
  delivers line times (see "Lyrics on the timeline").
- Restyling the WinAMP look. It keeps its own skins and is not touched.
- Free arrangement of settings, dialogs, menus and the sign-in page. They take
  colours, fonts and shapes from the theme and keep their structure.

## Anti-goals

Any of these would make the project a failure even if it runs:

- A theme can run code, reach the network, or read files outside the themes
  folder.
- A theme can lock the user out, for example by leaving no way to the settings.
- Oxytide animates while its window cannot be seen or the music is paused.
- Guessed word times are shown as if they were real.
- A function that exists today cannot be reached in Flood.

## Constraints

- Rust, egui/eframe 0.31 with the glow renderer. The cover effects already need
  OpenGL 3.3 or OpenGL ES 3.0, and the new effects may need the same.
- The smallest window is 960 × 600 points at 100 % interface size. The size
  setting goes up to 200 %, which leaves 480 × 300 points for the layout.
- On Wayland the app is not told that its window is minimised or covered.
- egui clips only to rectangles, has no variable font weights, and cannot
  stretch text in one direction. The sections below say how to get around that.
- The FFT behind `EqShared::spectrum` runs every 2048 samples, about 21 times a
  second. That is too coarse for a moving edge.
- Only about 4 MB of the stream are loaded ahead (`AHEAD` in
  `src/audio/stream.rs`), roughly half a minute of FLAC. The waveform of a whole
  song is not known while it streams.

## Approaches

1. **Building blocks.** The file sets colours, fonts, radii and spacing and
   picks from finished parts, such as `player = "flood"`. Least work and hard to
   break, but an arrangement nobody planned for is impossible.
2. **The window as a drawing (chosen).** The file also draws where everything
   sits, as a grid of names, and styles each element. Effects are built in. It
   costs more, because the main view and the detail view have to be rebuilt from
   separate pieces.
3. **Scripts and shaders in themes.** Everything would be possible, but a
   downloaded theme would run foreign code. Oxytide promises today that themes
   cannot do that.

Approach 1 does not cover the whole design, and approach 3 breaks that promise.

## The look

The numbers here come from the mockup that was approved. `vw` and `vh` are
hundredths of the window's width and height, `W` and `H` its width and height.

### Colours of a song

Every cover gives three colours: `dark`, `mid` and `light`.

- `dark` has the hue of the cover's main colour at 8 to 16 % lightness.
- `light` has the hue of its most vivid contrasting colour. It is lightened
  until its contrast to `dark` is at least 7.
- `mid` lies between them and keeps the main colour's saturation.
- A grey cover, or no cover, uses the colours in the theme file.
- The colours of the next song are worked out before it starts, so its cover is
  loaded ahead of time. Today they arrive after the change, which is too late for
  a hard switch.

With Flood the colours change hard with the song, as described below. Views
without the flood let them glide as they do today.

### Main view: Flood

The window shows two colours only, `dark` as the ground and `light` for text. A
flood of `light` rises from the left edge. Its front stands at the playing
position: at half the song, half the window is flooded. Everything under the
flood has its colours swapped, so text the front runs through is light on one
side and dark on the other. Covers keep their own colours.

Arrangement:

- Left, 190 points: Home, Search, Playlists, Mixes, Settings, then the
  playlists of the library as plain text. They fill the room below and scroll
  by themselves if there are more. "Playlists" and "Mixes" open the wall of
  covers described below. "Settings" opens today's menu with Rewind, jam, settings,
  WinAMP look and sign-out.
- Middle: the current page (playlist, search, artist, home, import, Rewind).
  Song rows are 46 points high and have a square cover of 36 points, without
  dividers. The playing song is heavier.
- Right, 30 vh wide: the cover, square, with the sung line below it. The column is
  `clamp(100, 30vh, 30vw)`, so at most 30 vw, and the page keeps its room in a
  narrow, high window.
- Bottom third: the song title across the window, as large as fits into 93.6 % of
  the width and 22 vh of height. Below it a thin line across the whole window shows
  how far the song is, and below that are the artist, the time and the controls.
  The time travels with the front inside the space between artist and controls.
  The column of the controls is `clamp(200, 52vw, 457)`, so it gets narrower in a
  small window. Its last button, with two arrows, opens the full-screen player.
  In a jam, a line with the number of listeners stands next to the artist and
  opens the jam panel.

The front moves with the music. At height `y` it is displaced by up to about
10 points at rest and about 110 points on a strong beat, as the sum of two sine
waves. The amplitude comes from the bass, with a delay towards the bottom, plus
one of seven frequency bands per height. When paused, the amplitude falls to
zero within about a second and the front becomes a straight line.

When the song changes, the ground takes the new colours at once. The old flood
runs out to the left within 1.1 seconds in the old colours, then the new one
begins. This takes 1.1 seconds with a crossfade too.

A click on a free spot of the bottom third opens the detail view, and so does a
click on the cover. Dragging sideways in the bottom third seeks: the full window
width is the full song. Title and artist stay links for a click, but a drag that
starts on them seeks too. A click on the line jumps to that place. With the pointer
in the bottom third, a handle shows where the front crosses the line, and a tick
with a time shows where a click would go. The full rules are in
`2026-12-27-flood-usability-design.md`.

While the page or the wall of covers is scrolled, the row of the title is 7 vh
high instead of 22, and the page gets the difference below its lower edge. At 900
points that is 135, about three more songs. At the top the title is large again.
The page does not move under the pointer, and a list too short to need the room
keeps the large title.

### The wall of covers

The wall shows the whole library as a grid of covers. It lies over the page, the
big cover and the sung line; `nav` and the bottom third stay where they are.

- **Opening.** A click on "Playlists" lets the wall flow in from the edge of `nav`
  to the right, with the same moving edge as the flood, in about a second. Esc,
  "Close" and another click on "Playlists" let it flow back.
- **Head.** The word "Playlists" in the display font, then "New playlist",
  "Import", "Downloaded only" (if downloads are signed in) and, at the right end,
  "Close".
- **Tiles.** Square covers at least 17.5 vh wide, as many per row as fit, with the
  name below. The order is the library's, Liked Songs first. The open playlist is
  heavier, and the one that is playing shows today's moving bars. The grid
  scrolls.
- **Pointing at a tile** puts the playlist's name into the big title at the bottom
  and its number of songs in the artist's place. The cover shows a play button.
  When the mouse leaves, the song's title and artist come back.
- **Clicking** the play button plays the playlist, or pauses it if it is playing.
  Anywhere else on the tile the click opens the playlist and closes the wall.
- **Right click** opens today's menu (Play, Open, Share, Edit details, Delete),
  with Shuffle, Add to queue and Download added. The playlists in `nav` have
  the same menu.
- **Mixes.** "Mixes" opens the same wall with the mixes of Home, each once and in
  the order of Home. Its head has only the word "Mixes" and "Close". A click on the
  other entry changes what the open wall shows, a click on its own entry closes it.
  Each of the two keeps its place. If no mix is known, the wall says why, and after
  a failed request it has a button "Try again". The full rules are in
  `2026-12-27-flood-usability-design.md`.

The flood runs over the wall and swaps its colours like everywhere else. The
covers keep theirs, even while the wall is moving.

### Detail view: Relief and Timeline

**Opening.** The flood's front opens to both sides and reveals the detail view.
The front becomes the playhead. Closing plays the same in reverse. Esc and the
close button close it.

**Relief.** In the upper part the cover lies as a landscape of 88 × 88 blocks,
tilted by about 48° and turned slightly by the mouse. Each block has the colour
of its place on the cover. Its height comes from three things: a small base, the
bass running outwards from the centre as rings over 0.77 seconds, and one of
eight frequency bands picked by the block's brightness. When paused, the blocks
sink and the cover stands up flat. A click on the relief plays or pauses.
*Settings → Appearance → Cover → Cover moves with the music* (on by default)
keeps the cover flat when it is turned off.
Neighbouring songs of the queue stand left and right of it, mostly outside the
window.

**Timeline.** In the lower part lies one time axis with the waveform of all songs
in the queue, one after the other. The playhead is a white line with the time
next to it. The played part has the song's `light` colour.

There are three zoom levels, chosen with a switch at the top right or
continuously with the mouse wheel:

| Level  | Shows | Playhead |
|--------|-------|----------|
| Queue  | The songs side by side, each as wide as it is long, with its cover above it | Moves, the songs stand still |
| Song   | A stretch as long as the song across 80 % of the width; it slides, so the neighbouring songs come into view at the ends | Fixed at 34 % of the width |
| Lyrics | A few seconds, with the lyrics running through the waveform | Fixed at 34 % of the width |

Between Queue and Song the playhead glides from one behaviour to the other.

The mouse on the waveform: a click jumps to that position, also into another
song. Dragging seeks. On Song and Lyrics the waveform is dragged along under the
playhead, on Queue the playhead follows the mouse.

The view opens on Lyrics if the song has timed lyrics, otherwise on Song. This
is decided again when lyrics arrive or the song changes, until the user picks a
level. A picked level stays while the view is open; picked Lyrics shows Song for
a song without timed lyrics. A drag seeks when the mouse button is let go.

**The queue level replaces the queue panel in Flood.** The mouse on the covers: a
click plays that song, or pauses if it is the current one. Dragging the covers
moves the row sideways, and so does a horizontal wheel; dragging the waveform
seeks as on the other levels. Pointing at a cover shows a button to remove it,
and a "Clear" button at the top right of the timeline empties the queue. Up to
nine songs fit into the window (the one before, the current one and the next
seven). Dragging reaches the rest, up to the 150 songs the queue panel shows
today. The row then stays for four seconds after the pointer last moved over the
view and glides back. The queue button opens the detail view on this level, and
pressed again it goes back to the level from before. From the keyboard it opens
the drawer, because on the level Tab reaches only the songs in view.

A click acts on the song that the mouse button went down on, or on nothing: if
the queue has changed before it was let go, other than by songs added at the
end, or if the pointer has moved away in between, nothing happens. In a jam the
entry of the room decides. A double-click on a cover plays its song and does not
pause it: for half a second, another click at the place of the one that started
the song does nothing. After a removal the covers close up, so a click plays or
pauses nothing until the pointer has moved. A button that comes to lie under the
pointer still removes.

**Everything else from today's full-screen player** opens in a drawer from the
right, 360 points wide. Two buttons next to the zoom levels open it: "Full
lyrics" for the whole text of the lyrics and "Credits". The jam panel uses the
same drawer. The drawer exists in both views and lies above everything else.

### Lyrics on the timeline

**Line times only (every TIDAL song today).** The first word of the sung line
stands at the playhead, in the song's `light` colour. The line stays there until
the next one starts. The change takes 0.45 seconds and ends exactly on the start
of the next line. Lines already sung are at 28 % opacity, coming ones at 50 %.

**Word times.** The text is fixed to the time axis and moves exactly as fast as
the waveform. The rules, in this order:

1. All words have the same height. The size is chosen once per song.
2. A word starts where it is sung.
3. Its width follows how long it is sung, but only between 0.85 and 1.3 times
   its natural width.
4. The space between words takes up the rest, and is at least 0.3 of the font
   size.
5. Where fast words do not fit, neighbours move aside together by the smallest
   amount that works (isotonic regression over the word positions).

The sung part has the `light` colour, the rest is white. There are no lines or
marks for held notes.

The data type for lyrics gets an optional list of word times per line. Word
times are never estimated from line times. Their source is LRCLIB, in a pull
request of its own that comes before the queue level and before step 6:
`2026-12-27-word-lyrics-design.md`. Until it is merged, the word mode is covered
by tests and by the demo mode only.

**The time that is shown is the one that is heard.** The player counts whole output
buffers of 43 to 46 ms and reports five times a second, so its place alone jumps by
up to that much. Each report is dated with the moment its place is heard, and the
shown time runs on from there (`src/app/heard.rs`). A small difference is worked off
by running up to a fifth faster or slower, never backwards. After a seek, a pause or
a gap in the sound the time stands until the ear has caught up, and before a start
that a jam has planned until that moment. A date more than 3 s ahead is not
believed (AirPlay's 2 s are the longest real delay); 60 ms are taken instead, as for
an output that gives no time. Lyrics, waveform,
playhead and the front of the flood share this time, so the lyrics need no fixed
delay of 60 ms any more. The setting for the lyrics' offset adds to it.

Lyrics can arrive a second time while the song plays, from another source. The
view then lays them out anew and shows the line for the present time.

Tried in the mockup and rejected: lyrics that run faster and slower than the
waveform, words of visibly different sizes, "_" lines for held notes, and
spreading a line evenly over its duration.

A song without timed lyrics shows only the waveform, and the Lyrics level is
greyed out.

### The waveform of a whole song

The timeline needs the loudness of the whole song in advance. While the detail
view is open, Oxytide loads the 96 kbit/s version of the current and the next
song in the background and keeps 100 loudness values per second of it. That is
about 2.7 MB of traffic for a song of 3:46, and 28 KB of memory. The audio itself
is thrown away. Downloaded songs are read from disk instead.

With *Data saver* as the streaming quality, only downloaded songs get one. The
exception is *Lyrics from LRCLIB, word by word*: the words need the waveform, so
with that setting on it is loaded all the same, also with *Waveform of the whole
song* off. A change of either setting counts at once, also for a load under way.

- The values stay in memory (at most 200 songs) and are never written to disk.
- The request starts two seconds after the song, so skipping through songs does
  not load anything, and playback always has priority.
- If it fails or is switched off, the waveform builds up while the song plays and
  the part ahead is a thin line.
- On the queue level, songs whose values are not known are plain blocks.
- *Settings → Appearance → Waveform of the whole song* switches it off.

Settled while planning step 5:

- The waveform that builds up while a song plays comes from the decoder of the
  playing song. It costs no traffic and is kept in every theme.
- A song is drawn by its own loudness. Its reference is the RMS that 99 % of the
  known values stay below. The height of a bar is the RMS of its stretch: at the
  reference it is the full height, and half the RMS gives half the height. The
  reference is at least 0.02, so silence and noise stay low.
- A quiet beginning says little about the rest of a song. Until the whole
  waveform is there, the reference is therefore at least 0.25 at first, and this
  lower bound sinks to 0.02 over the first minute of known values.
- When the whole waveform arrives, or the reference moves far at once, the bars
  glide to their new heights in about a second. Smaller moves of the reference
  ask for no frames of their own and use the ones that are drawn anyway.
- Playback has priority, and this is what that means: the loader starts only
  while every stream that plays or is fetched ahead for the next song has 3 MiB
  waiting beyond the decoder, or all of its file. When one falls below 2 MiB,
  the loader stops and closes its connection. It goes on when playback is ahead
  again. A download whose file has arrived as a whole takes nothing from the
  connection, so it is not stopped and finishes. After three such stops the song is left alone. A seek or a new song
  also makes the loader wait, but does not count, because a stream that has only
  begun says nothing about the connection.
- The loader asks TIDAL for the lowest quality only. If that fails, it does not
  fall back to a better one, and it does not try that song again in this run.
  Only a lost connection is different: the song is tried again after a minute,
  up to three times. It is one stream request per song, like the one the app
  sends when the pointer rests on a song. If TIDAL refuses a request (429 or
  403), that song is not asked for again, and nothing is asked for during the
  next 15 minutes. After a second refusal nothing is asked for in the rest of
  the run, also after signing out, unless a waveform came from TIDAL in between.
  A 403 about the song alone (sub status 4000 to 4999) is no refusal, but a
  failure of that song.
- A file is downloaded once, from front to back. Only an MP4 file whose index
  comes after the audio is opened a second time, within the same limits.
- When the stream of the playing song breaks off, the app asks for a new one and
  goes on at the same place. If the connection is gone, also at a second break,
  the app stays on the song, and *Play* goes on at that place. The next song
  comes only if TIDAL has no stream for the song, or if the stream itself breaks
  off again within ten seconds of music. If no song follows, the last one keeps
  its place, unless it cannot be played from there. A song that waits and is
  picked anew from a list begins at its start. Saved songs are not tried again,
  and a jam has its own rule.
- If a song that should be playing makes no sound for 3 seconds because its data
  is missing, the app says "Waiting for the connection…". The message stays
  until there has been sound for one second. Any newer message replaces it, and
  it comes back after that one if there is still no sound.
- The loader uses a quarter of one processor core. Songs longer than 20 minutes
  and songs without a length are not loaded.
- On the queue level, saved songs in view are read from disk as well.
- Nothing is loaded in the demo mode (its waveforms are made up), in a hidden
  window, or with the detail view closed. Offline, only saved songs are read.

## Theme files

### Which format a file has

`format = 2` marks the new format. A file without `format` is a colour theme of
the current kind. It is read by the current rules and shown with the Glass
arrangement, so it looks the same as today.

### Example

This is Flood itself, shortened:

```toml
format = 2
name = "Flood"
author = "paul_wtf"
description = "The song floods the window."

[colors]
source = "cover"            # "cover" or "fixed"
recipe = "duo"              # "duo" (dark, mid, light) or "glass" (see below)
dark = "#1b1030"            # used for "fixed" and for grey covers
mid = "#5b3f9e"
light = "#d9c8ff"
background = "dark"
text = "light"
text_dim = "light 80%"
accent = "light"
panel = "dark"

[fonts]
display = { family = "Unbounded", weight = 700 }
text = { family = "Onest", weight = 400 }
strong = { family = "Onest", weight = 700 }

[shape]
radius = 0
gap = 0
border = 0

[motion]
amount = 1.0

[main]
background = "flood"
padding = ["5vh", "3.2vw", "14", "3.2vw"]
columns = ["190", "1fr", "clamp(100, 30vh, 30vw)"]
rows = ["clamp(100, 30vh, 30vw)", "1fr", "auto"]
column_gap = "40"
layout = """
nav  content cover
nav  content lyrics
foot foot    foot
"""

[main.foot]                 # a group: a drawing inside the drawing
click = "detail"
drag = "seek"
columns = ["auto", "auto", "1fr", "clamp(200, 52vw, 457)"]
rows = ["22vh", "24", "48"]
layout = """
title  title  title title
seek   seek   seek  seek
artist status time  controls
"""

[main.title]
font = "display"
size = "fit"

[main.seek]
style = "line"              # "bar" is the classic seek bar

[main.status]
show = ["jam"]

[main.time]
follow = "flood"            # moves with the front, inside its own cell

[main.controls]
style = "plain"             # "round" or "plain"

[main.content]
rows = "covers"             # "covers" or "text"
size = 34                   # of the page's name

[detail]
background = "dark"
rows = ["10vh", "1fr", "27vh", "60"]
columns = ["1fr", "auto", "auto", "auto"]
layout = """
title    tabs     levels   close
relief   relief   relief   relief
timeline timeline timeline timeline
controls controls controls controls
"""

[detail.tabs]
style = "drawer"            # "Full lyrics" and "Credits" open the drawer

[detail.timeline]
playhead = "34%"
```

### The drawing

- `layout` is a grid. Each line is a row, each word a cell. `.` is an empty cell.
  The same name in neighbouring cells makes one larger area, which must be a
  rectangle.
- A name that is not an element is a **group**: a section of that name holds a
  drawing of its own, with its own `columns`, `rows` and `layout`. A group can
  have a background, border, radius and padding, so it is also how several
  elements share one card. Groups can be nested three deep.
- Every name may appear once per view. To show an element twice, add a word after
  a hyphen: `cover-large` is a second `cover` with its own section
  `[detail.cover-large]`. Only `content` cannot be drawn twice.
- A drawing with its groups has at most 64 elements and 64 groups. Each narrow
  drawing counts on its own.
- `columns` and `rows` give one size per column and row: a number (points), `vw`,
  `vh`, `%` of the surrounding drawing, `auto` (as large as the element needs),
  `auto(cover-large)` (as large as that one element needs, whatever else is there),
  `fr` (a share of what is left), or `clamp(280, 42%, 560)` with a smallest,
  a wanted and a largest size. A size can be at most 100,000 points, 100,000 `fr`,
  or 10,000 `vw`, `vh` or `%`. A file with a larger one is refused.
- A group in `[main]` can have `rows_scrolled`, the heights of its rows while the
  page is scrolled. A row that changes needs points, `vw`, `vh` or a `clamp` of
  these in both lists, and never gets higher. The page and the play button need
  their room in both. Elsewhere the key is a warning. The name stays free for areas.
  All rules are in `2026-12-27-flood-usability-design.md`.
- `auto` measures what lies in that column or row alone. An element that covers
  several is not measured. An empty group with a column of 180 therefore means
  "at least 180 wide".
- A column or row that is `auto` and empty takes no room, and neither does the gap
  next to it. A closed queue panel disappears this way.
- A cover is never larger than its area. In a low window Glass's large cover
  shrinks, but the words below it keep 180 points of width, or the room there is.
- An element is clipped to its area. Only `relief` may paint beyond it, below the
  other elements. Text that does not fit ends in "…".
- `[[main.narrow]]` and `[[detail.narrow]]` give another drawing below a width:
  `below = 1100` plus its own `columns`, `rows` and `layout`. What is not given is
  taken from the main drawing. A view can have at most 8 of them. Flood brings one
  for less than 900 points (no cover column) and one for less than 640 (no `nav`;
  its entries move into a menu button).
- If the fixed sizes do not fit the window, they shrink in proportion, so nothing
  ever ends up outside. If `controls` still gets too little room, it moves its
  last buttons into a "…" menu.
- `content` always gets 240 × 240 points, or half the window if that is less, and
  `controls` with `play` gets room for that button. If a drawing would leave them
  less, its fixed sizes, gaps and padding shrink together until they have it, and
  what `auto` measures shrinks last. Columns and rows are judged separately: a
  lack of width never makes a row lower. Nothing jumps while a window is resized,
  except at `below` and where a button moves into the "…" menu.
- This applies to every file of format 2. Glass, the built-in theme, and the old
  colour themes keep their sizes in every window.

### What a click does

Every group and every element can have `click` (`"detail"`, `"play"` or `"none"`)
and `drag` (`"seek"` or `"none"`). They apply where nothing inside handles the
mouse itself. A button takes both. A link takes the click, but a drag that starts
on the title, an artist or the note of a jam seeks. If a file says nothing, two
things in the main view have `click = "detail"`: the outermost group around
`controls`, and `cover`. Neither gets it inside a group that already has a
`click`. A theme in which nothing opens the detail view is allowed; the "…" menu
and the key F open it in every theme. F is a new shortcut.

Dragging the width of the window goes through the whole song. The song jumps when
the mouse button is let go, and the time shows the new place until then. If the
song changes during a drag, the drag is over.

### What a file may leave out

`name` is required. A missing `[colors]`, `[shape]`, `[main]` or `[detail]` is
taken from Glass as a whole, also now that Flood is the default. Version 1.5.0
documented it that way, and Flood's `[main]` needs the `duo` recipe, which a
file with colours of its own may not have. Who wants to build on Flood copies
it. A missing `[fonts]` is the default font, a missing `[motion]` the full
amount. If `[main]` or `[detail]` is there, it needs a `layout`. All other keys
have a default value, listed in `API.md`.

### Elements

| Name | Main | Detail | What it is |
|------|:----:|:------:|------------|
| `content` | required | | The current page. `size` is the size of the page's name, from 1 to 64 points and 25 if left out |
| `nav` | yes | | Home, Search, Playlists, Settings and the library. `show` picks the parts and can add Mixes, which is not there without it. `style` is `text` (the names of the playlists, and "Playlists" and "Mixes" open the wall) or `covers` (the whole library with "New playlist" and the downloads filter, collapsible, as today) |
| `home`, `search`, `settings` | yes | yes | The single buttons and the search field |
| `cover` | yes | yes | The cover, in the detail view with today's transitions, reflection and foil |
| `title`, `artist`, `time` | yes | yes | Text; `size` is a number or `"fit"` |
| `status` | yes | yes | Quality, crossfade, jam; `show` picks the parts |
| `controls` | required | yes | `buttons` lists them in order: shuffle, previous, play, next, repeat, like, volume, queue, detail. The last opens the detail view and closes it. `style` is `round` (fields around the buttons, as in Glass) or `plain` (icons of 21 points in fields of 42, without circles) |
| `seek` | yes | yes | `style` is `bar` (the classic seek bar with times) or `line` (a thin line across the window, 24 high with the time under the pointer) |
| `lyrics` | yes | yes | `style` is `line` (the sung line in as many rows as fit, no room while nobody sings; an `auto` row asks for two at most) or `column` (today's view) |
| `queue` | yes | yes | The queue panel. In the main view it takes room only while it is open |
| `relief`, `timeline`, `levels` | | yes | As described above. Each at most once in a drawing, and a drawing with a `timeline` needs `levels`. In a view with `levels` the first button of `tabs` reads "Full lyrics". |
| `tabs` | | yes | Lyrics text and credits. `style` is `switch` (as today, for a `lyrics` column beside it) or `drawer` |
| `close` | | yes | Closes the detail view |

Every element takes the common keys `font`, `size`, `color`, `background`,
`radius`, `border`, `padding`, `align` and `valign`. A text `size` is at most 400
points. A view with its narrow drawings has at most two pairs of font and size
above 100, because egui keeps the letters of every font and size in one texture.
`background` in `[main]` and `[detail]` is a colour, `flood` (main only), `cover`
(the blurred cover) or `fluid` (today's drifting gradient).

`effects = true` on a `cover` does nothing in a view with the flood and gives a
warning. The tilted cover reaches beyond its area and would need a hole in the
flood that changes with every frame.

A theme can make that texture at most 4096 × 4096 pixels large, and some graphics
cards allow less. Before Oxytide draws a view, it works out how much room the
visible letters need. If the letters need too much room, it lowers the largest
text sizes until they fit. This mostly happens at 3 or 4 pixels per point, or with
several long texts at 400 points. For the sung line it counts the letters of all
lines, so that large text keeps its size from line to line. It can shrink once
during a song, when the lyrics arrive.

`size = "fit"` is the largest size, in steps of 4 points from 12 up to 400, at
which the text fills at most its area. It counts as one of the two pairs above
100, however often the element is drawn. Its column and row cannot be `auto`: the
text asks the area for its size, so the area cannot ask the text.

### Functions without a place

A theme may leave elements out. Their functions stay reachable:

- No `search`: the search page has the field at its top, and Ctrl + F opens it.
- No `queue`: the queue button opens the detail view on the queue level if that
  has a `timeline` and a `relief` with room for a cover and its button, otherwise
  the drawer. Without the covers of the relief no song could be removed.
- No `close`: the button is drawn in the top right corner.
- No `tabs`: "Full lyrics" and "Credits" are in the "…" menu of `controls` and open
  the drawer.
- No `queue` and no `status`: the jam panel opens from the settings menu, in the
  drawer.
- No `nav`: the settings menu has an entry "Playlists" that opens the wall. In a
  theme without a `flood` background the wall fades in instead of flowing. Below it
  is "Mixes", but only in a theme that has `"mixes"` in the `show` of a `nav` in
  another drawing. In every theme Home lists the mixes.

An element is left out if it is not in the drawing for the present window, which
can be a narrow one, or if its area is too small to use. `search`, `queue`,
`status` and `nav` are looked for in the main view, also while the detail view is
open, because closing it leads to them. `close` and `tabs` are looked for in the
detail view, and `settings` in the view that is shown.

If no `controls` have room for the "…" button, its entries are in the settings
menu. In a view without `settings` they are under a "…" button in the top right
corner.

A theme is refused if it has no `content`, no `controls` with `play`, or neither
`nav` with settings nor `settings`. It is also refused if one of these, or a
group with one of them, is in a column or row of size 0, in a narrow drawing as
well. The same goes for `content` and `controls` with `play` in a column or row
that is too small for them in every window, such as 40 points for the page. In
addition, Ctrl + , opens the settings in every theme. This is a new shortcut.

### Colours and readability

A colour is `#rgb`, `#rrggbb`, or one of `dark`, `mid`, `light`, each optionally
followed by an opacity such as `80%`. Outside `[colors]`, every name from there
works too, for example `background = "panel"`. Light themes are allowed in
format 2.

`recipe = "glass"` is today's way to get colours from a cover: an accent, a dark
tint for the panels and three colours for the wallpaper, with panels that get
more opaque on bright covers. It gives the names `accent`, `panel`, `text` and
`text_dim` instead of `dark`, `mid` and `light`, and takes the keys of today's
`[colors]` for `source = "fixed"`. One of these keys, `wallpaper`, cannot be used
as a colour elsewhere, because it holds up to three. Glass uses this recipe, so
its colours are exactly the current ones. `flood` as a background needs `duo`.

Text colours are moved towards black or white until their contrast to the ground
below them is at least 4.5. For Flood this is checked on both sides of the front.
If `dark` and `light` are too close for that, `light` is moved away from `dark`
first.
A translucent background over the wallpaper gets more opaque where no text colour
could be read on it otherwise.

### Fonts

Oxytide ships Unbounded (700) and Onest (400, 600, 700) as separate static files,
because egui cannot read weights from a variable font. Both are under the Open
Font License; the licence texts go next to the files and the fonts are named in
the README. `"Default"` is the font used today.

A theme can also name a `.ttf` or `.otf` file that lies in the themes folder. The
name must not contain a path, and the file may be at most 5 MB. If it is missing
or broken, the default font is used and the theme picker says so. Characters a
font does not have come from the default font.

The file is checked before egui sees it, because egui panics over broken fonts
and a small file can hold letters that take hours to draw. These are refused:

- a link that leads out of the themes folder; the file has to be copied there
- a collection of fonts (`.ttc`) with another ending
- a letter more than 7 font sizes wide or 3.5 high, and lines that are less than
  half a font size or more than three high
- a letter with more than 4,500 points and calls or an outline longer than 100
  font sizes, or 10 million points and calls in all letters
- letters that are too much for a screen: the 200 heaviest may have 200,000 points
  and calls, outlines of 7,500 font sizes and boxes of 600 squares of the font
  size, about twice what 419 real fonts need

Up to 16 letters that are too large or too complicated on their own are left out
and come from the default font, unless the app itself writes them, and the theme
picker says so.

The weights of a variable font are ignored. So are letters in the range where the
app has its icons (U+E000 to U+F8FF).

While a theme has its own fonts, the font texture is at most 8,192 pixels wide and
high, and what a frame needs of it has to fit into 16.8 million pixels. If the
letters do not fit, the default font is used on that screen, and the theme picker
says that too.

### Problems in a file

- The size limit is 64 KB.
- A file that cannot be used is listed below the picker with the line and the
  reason, for example `line 24: "titel" is not an element, did you mean "title"?`
- An unknown key is a warning, not an error, so newer themes work in older
  versions.
- If the theme in use is a user's file, it is checked once a second for changes
  while the window is open, with or without focus. If the new version is broken,
  the last good one stays and a toast names the reason.

### Picking and copying

The picker in *Settings → Appearance* shows Flood, Glass and the user's themes.
"Copy this theme" writes the current theme as a new file into the themes folder
and opens the folder, so nobody starts from an empty file.

Settings that only matter for some themes (cover transition, reflection, foil,
depth blur, fluid gradient, blurred backdrop) are hidden while the current theme
does not use them. Their values are kept, and one line on the page says where
they went. "Match the interface to the cover" stays and turns
`source = "cover"` into `"fixed"`.

### Who gets which look after the update

- No theme chosen: Flood. The setting stays empty, so "no choice" and "Flood
  chosen" remain two things. *Copy this theme* then copies Flood.
- The toast is owed only by a settings file from before the update. It reads
  "New look: Flood. The one from before, Glass, is in Settings → Appearance →
  Theme.", stays 12 s, and waits until Flood is really seen: signed in, WinAMP
  look off, shaders working, window not hidden. It counts as read when it has
  run its whole time.
- A colour theme chosen: that theme, with the Glass arrangement, as before.
- A chosen file that is gone or cannot be read: Glass, as before, and the
  picker says why.
- WinAMP look on: nothing changes.
- No OpenGL 3.3 or ES 3.0, or the shaders fail: Glass instead of Flood, with a
  note in the picker and no toast. In other themes a `flood` background becomes
  a plain one and `relief` a flat cover.
- A software renderer gets Flood like everyone else. On llvmpipe with 32
  threads the main view took 216 % of one core in Flood and 247 % in Glass.

## Motion and CPU

- New setting *Settings → Appearance → Motion*: **Full** (default) or **Calm**.
  With Calm the flood's front is straight, the relief does not react to the music
  and only turns with the mouse, and the timeline still runs.
- Full, in the focused window: whatever moves is drawn as often as its screen
  refreshes, in every design and view. There is no upper limit. Until 2026-12-27 it
  was 60 frames a second in the detail view and 30 in the main view, which looked
  jerky on fast screens. What moves less than a pixel per frame is drawn when it
  has moved one, and Glass's lyrics column only while it scrolls.
- Calm: at most 60 in the detail view and 30 for the flood in the main view. The
  straight front still moves on with the song.
- Window visible but without focus: at most 60 in the detail view and 30 in the
  main view, in Calm 30 and 15 for the flood and the relief.
- On Wayland the compositor sets the pace. A frame begins when the compositor has
  asked for the next picture (`FrameWatch::wait` in `src/activation.rs`). One
  picture at most is under way, so a machine that is too slow leaves out frames
  and queues none, and a window on another screen follows that one's rate.
- That wait ends after 50 ms, because a window nobody sees gets no answer. Nothing
  waits again until there is one, so a hidden window holds up the app only once.
  Until it counts as hidden, 6.9 ms pass between two frames.
- Elsewhere vsync sets the pace.
- Rejected: a setting for the frame rate, because nobody should need it; vsync
  through EGL on Wayland, because it blocks while the window is hidden; and a timer
  at the monitor's rate, because it drifts against the screen and shows some
  pictures twice.
- egui takes its predicted frame time off every interval passed to
  `request_repaint_after`. A helper adds it back, and all timed redraws go through
  that helper. The app tells egui the measured time between two pictures of the
  screen, so the first step of a glide fits the screen too.
- Covers from the disk are decoded inside a frame for half the time between two
  pictures, at least 2 ms and at most 6. A cover of a row takes 0.1 ms, one of a
  tile (320) 0.4, one of 750 pixels 2.5 and one of 1280 pixels 7.3. The largest is
  longer than a picture at 240 Hz, so it still costs one or two.
- Lyrics without word times rest on whole pixels, where they are sharp, and glide
  between them.
- The rows of `rows_scrolled` glide for a quarter of a second, in Calm too, and ask
  for frames only on the way. A hidden window jumps. Fitted text is laid out in its
  size at rest and scaled, so no frame on the way draws new letters.
- The relief steps down by the time between frames (22 ms), so a fast screen does
  not trigger it.
- Paused, once everything has settled: no animation. The app still wakes up twice
  a second, as today, because `tick()` handles network and audio events there.
- Window not visible: no animation and no loading of waveforms, only those slow
  wake-ups. The app uses what the window system reports about minimised and
  covered windows. Wayland reports nothing, so there the app asks the compositor
  for frame callbacks on its surface (`src/activation.rs` already talks to it) and
  treats a window that gets none for a second as not visible. Where a system
  gives no usable answer, a window without focus is drawn every 150 ms while
  music plays, as today.
- `[motion] amount` in a theme scales the movement from 0 to 1.

Target, measured in a release build on the same machine with a playlist of 500
songs open and the playing song in view: per frame, Flood's main view needs at
most as much CPU as today's main view, and the detail view at most 1.5 times as
much as today's full-screen player. The comparison is per frame because today's
app draws twice as often as intended (see "Probe results"), and that may be fixed
before the new views arrive. The pull requests for the two views measure again,
with the complete interface.

If the main view misses the target there, the interface is laid out only 7 times
a second and kept as a picture, and only the flood is drawn over it 30 times a
second.

## How to build it

These are proposals from reading the code. The builder may choose another way if
the result is the same.

**Swapping the colours under the flood.** Drawing the interface twice is not
possible with rectangular clipping and would cost double. Instead, a paint
callback after the interface copies the framebuffer into a texture and draws the
flood's shape with it. Every pixel of the interface is a mix of `dark` and
`light`. The shader works out how far it lies between the two and mixes the
flood's own two colours the other way round, antialiased edges included. The
flood's colours can be those of the song before, which the song change needs. The
shape has holes where covers are. This only works if the main view uses nothing
but the two colours and their mixes, so in Flood:

- the translucent white of cards, lines and edges (`CARD`, `LINE`, `EDGE`) becomes
  a mix of the two colours, made with `gamma_multiply` or already opaque, because
  `Color32::from_rgba_unmultiplied` gives colours beside the line between them;
- warnings are marked with an icon instead of red.

The front's smooth edge comes from the shader, which gets the front as 129 `x`
values. The mesh only leaves out the covers.

A hole in the mesh has a rectangle, a corner radius and a clip rectangle. A cover
that is cut off by scrolling needs the last one: it has round corners only where
its own corners can be seen. Round corners are part of the outline of the hole,
with as many parts as egui uses for the cover itself, so both have the same edge.
The two edges are smoothed on their own, and a thin dark line stays visible
between them inside the flood. Flood itself has square covers.

**Opening the detail view.** While it opens or closes, draw the main view with its
flood, copy the framebuffer in the same way, draw the detail view over it, and
draw the copy on top outside the opening. The copy is taken anew for every frame.
With a single picture from the start, the wave in it would not match the moving
front when the view closes.

Step 5 builds it another way, because two views in one frame would register the
pieces they share twice. One view is copied once and the other is drawn live.
While opening, the copy is the main view and the detail view is live. While
closing, the copy is the detail view and the main view is live, so the closing
edges meet the moving front. The playhead glides from the front when the view
opens and does not glide back when it closes.

**Relief.** One instanced draw call in a paint callback, as in `src/cover3d.rs`.
It draws into its own framebuffer with depth and 4× multisampling, which is then
drawn into the window. `NativeOptions` stays as it is, no block has to be sorted,
and the edges are smooth. This costs about 20 MB of graphics memory at 1440 × 900
and about 135 MB in a 4K window, so the target is no larger than the relief needs
and is freed when the detail view closes. Its centre is measured on the window; an
area cut off at the top must not push the relief down. Without OpenGL 3.3 or
ES 3.0, or if the multisampled framebuffer is not complete, the cover stands flat.

Step 5 adds two limits. The target has at most 2.4 million pixels (about 86 MB);
a larger relief is drawn smaller and stretched, which only reaches 4K windows.
And the relief steps down by itself: if frames come later than 22 ms while 60 a
second are asked for, it draws 44 × 44 blocks, then drops the multisampling.
Late frames can come from a busy machine, so an opening of the detail view at
least 5 minutes later tries the better level again; if that fails at once, the
wait doubles, up to an hour. A target that is not complete goes the same way
down, stays there until the window is opened anew, and in the end the cover
stands flat. Gaps of up to a second count. A step down for late frames is kept
when the window closes to the tray. A software renderer starts at the last step
and stays there: it could draw finer blocks in time, but takes several cores for
them.

**Stretched words.** Take the triangles of the laid-out text and scale their `x`.
While zooming, scale them too instead of laying out the text at every size,
because each new size fills egui's font texture. For the same reason the title's
fitted size is rounded to steps of 4 points.

**Live values.** Run the analyser every 1024 samples, and every 2048 from
88.2 kHz on, where that is often enough. Smooth between two results in the
interface. The bass value is kept for 0.77 seconds for the rings. The equaliser
page and the WinAMP look read the same analyser and must look the same as before,
so they keep a value of their own every 2048 samples. The smoothing for the front
depends on time and is equally fast at every sample rate.

**Structure.** `src/app.rs` has more than 7,500 lines. New code goes into its own
modules:

| Module | Job |
|--------|-----|
| `src/theme/` | Reading, checking and watching theme files; replaces `src/theme_file.rs` |
| `src/theme/layout.rs` | From a drawing and a window size to rectangles, without egui's `Ui` |
| `src/app/pieces/` | One function per element |
| `src/flood.rs`, `src/relief.rs`, `src/timeline.rs` | The effects (`src/flood_gl.rs` and `src/relief_gl.rs` hold their OpenGL parts) |
| `src/envelope.rs` | Loading and keeping whole-song waveforms |

Fixed sizes and colours in the interface code (about 380 places) become roles
from the theme, such as `theme.radius` and `theme.text_dim`.

## Numbers from the mockup

Starting values, to be tuned against real music. `kick` is the loudness of the
bass and `band[k]` that of one frequency band, both from 0 to 1.

- **Front.** `t` is the time in seconds, `y` the height in points, `q = y / H`.
  Amplitude `a = 12 + 60 · kick(q · 0.35 s ago) + 44 · band[6q](q · 0.1 s ago)`,
  with a smooth change between neighbouring bands. Displacement
  `0.5 a · sin(0.021 y + 2.1 t) + 0.32 a · sin(0.052 y − 3.3 t)`.
- **Block height**, where the whole cover is 2 wide: `0.03 + 0.4 · kick(ring) · (0.3 + b) +
  0.36 · band[8b] · b`, where `b` is the block's brightness and `ring` grows from
  the centre to the corners over 0.77 seconds. Left sides are shaded to 62 %,
  front sides to 40 %, and the top gets brighter with its height.
- **Relief.** Centre at 36.5 % of the height, at most 57 vh or 42 vw wide. With
  60 vh the flat cover reached into the waveform.
- **Waveform.** Up to 13.5 vh above and below its centre; bars of 3.6 points
  every 5 points, on the queue level 1.6 every 3. The part ahead has 38 %
  opacity.
- **Lyrics.** With line times the font size is 8.4 vh, or less so that the longest
  line fills at most 62 % of the width. The next line follows after a gap of 1.5
  font sizes. With word times the zoom is between 220 and 360 points per second,
  so that 95 % of the words fit without moving, and the font is at most 8.1 vh.
- **Opening.** The view follows its goal with a speed of 4.2 per second
  (exponential), so it is open after about a second.
- **Controls.** Plain filled icons of 21 points in fields of 42, without circles.
- **Type.** Song rows 16.5 points, the page's name 34 in the display font, the
  sung line below the cover 19.

## Probe results

Step 1 of the work, done on 2026-12-23. The probe drew the colour swap, the
opening and the relief inside the real app, with 500 songs in the list and a
made-up beat. The machine has a Ryzen 9 9950X3D and a GeForce RTX 4090 and runs
Hyprland.

CPU in per cent of one core, release build, each view measured twice:

| View | Today | Probe |
|------|-------|-------|
| Main view | 6.1–6.6 at 60 frames per second | 1.4–1.5 at 30 |
| Main view, covers in the song rows | 6.7–7.2 at 60 | 1.7–1.9 at 30 |
| Full-screen player / detail view | 5.4–6.1 at 144 | 2.6–2.7 at 59 |
| Halfway through the opening | | 3.7–3.9 at 59 |
| Paused | 0.2 at 2 | 0.0–0.1 at 2 |

Per frame, the flood costs about half of today's main view, but the detail view
slightly more than today's full-screen player, which would need 2.3 to 2.5 % at 60
frames per second. The detail view only comes out ahead because it draws less
often. The probe has fewer controls than the finished views will have, and we have
not tried slower graphics cards. An integrated one has to be measured before
step 5. The probe's machine has none switched on. The measurement does not hold
step 5 up: it is done at any time before the first pull request of step 5 if
such a card is there by then, and otherwise that pull request says that the
relief's step-down was only tried on a software renderer.

- **Colour swap.** Plain areas on both sides of the front are correct to within 2
  of 255 at 100 % and 150 % interface size and during a song change. The edges of
  text and of the front were checked by eye. The kept picture was not needed.
- **Window sizes.** Ten sizes, 960 to 1800 points wide and 600 to 1050 high, showed
  no error once they had settled. At 1800 × 640 the probe's hand-placed list ran
  into the title, so the tests for the grid include wide and low windows.
- **Wayland.** Frame callbacks work on Hyprland. A window on a workspace nobody
  sees is noticed after about a second and drawn twice a second from then on. When
  it came back in the live test, it ran at full speed at once. A window covered by
  another one was not tried.
- **Today's frame rates.** Because of the 1/60 second that egui takes off, today's
  app draws 60 frames per second where it asks for 30, and 144 where it asks for
  60.

The look was approved in the running probe. Two things changed afterwards: song
rows have covers, and the library has the wall of covers.

A review of the probe's code found mistakes that the real code must not repeat:

- Textures, buffers and shaders belong to one OpenGL context. They are dropped when
  the window closes to the tray and made anew when it opens, as `cover3d` does
  today. This includes the state "shaders failed".
- The flood is drawn below menus, dialogs, toasts and the drawer. In the probe it
  painted over them. The wall of covers belongs to the main view and lies under
  the flood.
- A cover's hole in the flood is as large as the part of the cover that is drawn.
  Rows cut off by scrolling need egui's clip rectangle for that, and a cover that
  has not loaded gets no hole.
- After a pause, frames are half a second apart. The first step of a new motion
  uses the time of one frame, or it starts with a jump. All gliding values depend
  on time and never on the number of frames.
- An answer to a frame callback wakes the interface. Otherwise a window that is
  uncovered can stay still for up to half a second.

### Flood's detail view, finished

Measured on 2026-12-26 on the probe's machine, in a headless sway, at
1440 × 900 with 500 songs open and a made-up beat. Demo mode needs debug
assertions, so the measuring build has release settings with debug assertions in
the `oxytide` crate alone. The demo decodes no sound. CPU is the mean of runs of
30 s; instructions are counted per frame.

| State | Thousand instructions per frame | Against Glass | % of one core | Frames a second |
|---|---|---|---|---|
| Glass's detail view, the reference | 3000 | 1.00 | 7.4 | 144 |
| Flood, Lyrics | 2028 | 0.68 | 3.3 | 60 |
| Flood, Song | 2247 | 0.75 | 3.1 | 60 |
| Flood, Queue | 4406 | 1.47 | 4.5 | 60 |
| Flood, opening and closing | 3070 | 1.02 | 3.5 | 55 |
| Flood, Calm on Song | 2150 | 0.72 | 0.7 | 10 |
| Flood, without focus | 2249 | 0.75 | 1.7 | 30 |
| Flood, paused | 2152 | 0.72 | 0.2 | 2 |
| Flood, hidden | 2235 | 0.75 | 0.2 | 2 |

Every state meets the limit of 1.5 times the reference. Queue, at 1.47, has
little room left. Paused and hidden stay below 0.5 % with two frames a second.
The main views take about half the instructions per frame that they took before
step 5 (3.8 against 7.5 million in Flood, 4.4 against 8.0 in Glass), because the
songs of an open playlist are no longer copied for every frame. The rows for
Lyrics, the frame times and the graphics memory were measured before the last
fixes.

- **Frame times.** On an idle machine the detail view draws 59.8 frames a second,
  and the longest gap is 17 ms. With 32 busy processes the longest gap is 20 ms,
  with 64 it is 23 ms. The relief stays at its finest step. An opening takes
  1.3 s and a closing 1.0 s.
- **Graphics memory,** in MB before the detail view, with it and after closing it:
  73, 99 and 81 at 1440 × 900; 135, 208 and 161 at 2560 × 1440; 175, 304 and 217
  at 3840 × 2160, where the relief's target is at its limit. What stays after
  closing does not grow with further openings.
- **Software renderer.** It now starts at the plainest step. A trial build of
  that change, on llvmpipe with 32 threads, drew Song at 60 frames a second with
  336 % of one core. Glass's detail view took 1385 % at 136 frames a second
  there.
- **Step-down.** It happens by itself and is logged. On llvmpipe with one thread
  at 2560 × 1440, before software renderers started at the plainest step, the
  relief got there after 42 s and then drew 13 frames a second. On the graphics
  card it did not step down while playing, idle or with 64 busy processes, nor
  paused, hidden, without focus or in Calm.
- **OpenGL versions.** With Mesa's software renderer, OpenGL 3.3 and OpenGL ES
  3.0 show Flood with its relief, and OpenGL 2.1 and ES 2.0 look like Glass, with
  a warning in the log.

Not tried: an integrated graphics card, old OpenGL versions on a graphics card
(the NVIDIA driver hands out its newest one), and the tray icon itself. The
window was hidden to the tray and shown again through the app's own calls.

### Even time and the screen's frame rate

Measured on 2026-12-27 on the same machine, in a headless sway at 1440 × 900 with
500 songs open, real playback into a sound server without a device, and the same
kind of build as above. Another build was running, with a load of 4 to 38 on 32
threads, so the per cent of a core are rough. The instructions are not affected.
Each pair is before → after.

Evenness on the Lyrics level over 18 s:

| Screen | Frames a second | Jumps over 3 ms | Frames backwards | Lyrics against the sound, 1st to 99th percentile |
|---|---|---|---|---|
| 60 Hz | 59 → 60 | 88 → 0 | 14 → 0 | −10 to +30 ms → 0 ms |
| 165 Hz | 59 → 150 | 83 → 0 | 15 → 0 | −9 to +28 ms → −0.2 to +0.3 ms |
| 240 Hz | 59 → 223 | 87 → 0 | 13 → 0 | −16 to +28 ms → −0.4 to +0.4 ms |

| View, playing | Thousand instructions per frame | Frames a second at 60, 165 and 240 Hz | % of one core at 60, 165 and 240 Hz |
|---|---|---|---|
| Lyrics | 1547 → 1536 | 60, 60, 60 → 54, 146, 198 | 3.5, 5.3, 3.6 → 5.7, 7.2, 14.5 |
| Song | 1698 → 1688 | 60, 59, 60 → 59, 152, 222 | 7.2, 5.6, 5.8 → 6.2, 13.5, 15.1 |
| Queue | 2990 → 2980 | 60, 60, 60 → 60, 159, 238 | 5.5, 4.2, 4.4 → 4.7, 8.9, 13.1 |
| Flood's main view | 2237 → 2221 | 30, 30, 30 → 61, 119, 232 | 2.7, 3.3, 3.4 → 4.4, 13.7, 10.3 |
| Glass's full-screen player | 2423 → 2456 | 144, 144, 144 → 60, 75, 85 | 6.7, 6.5, 6.7 → 3.7, 4.4, 4.6 |

| State, at 240 Hz | Frames a second | % of one core |
|---|---|---|
| Lyrics, paused | 2 → 2 | 0.1 → 0.1 |
| Lyrics, hidden | 2 → 2 | 0.2 → 0.2 |
| Lyrics, without focus | 30 → 60 | 2.0 → 3.9 |
| Flood's main view, without focus | 15 → 30 | 1.2 → 2.3 |
| Lyrics, Calm | 59 → 60 | 4.3 → 5.7 |

Glass drew at up to 144 whether its lyrics column moved or not. It now does so only
while something moves.

The full 165 and 240 were not reached. The times between frames (16.6, 6.5 and
4.3 ms) suggest that the headless compositor counts 16, 6 or 4 ms from the last
picture instead of following a clock, and the other build took its share. How
evenly the frames arrive on a real screen was not measured.

## Order of work

Each step is its own pull request and leaves a usable app. Flood becomes the
default only in the last one.

1. **Probe, thrown away afterwards:** colour swap, opening and relief in egui with
   the real frame cost, and frame callbacks on Wayland. Done, see "Probe results".
2. Roles for colours, fonts and shapes. The app looks the same as before.
3. The format, the grid and the elements, in two pull requests. In the first,
   Glass becomes a file and nothing looks different. The second lets users write
   such files, with the picker, reloading, copying, the drawer and a description
   in `API.md`.
4. Flood's main view with the wall of covers, selectable.
5. The detail view with relief, timeline, queue level and waveforms, in three
   pull requests. Relief and timeline and the loading of whole-song waveforms
   are merged; the queue level is built. Plan:
   `docs/superpowers/plans/2026-12-25-design-detail.md`.

   Word-by-word lyrics from LRCLIB come next, before the queue level. They were
   planned for after step 6 and moved forward because the timeline is where
   they show. Design: `2026-12-27-word-lyrics-design.md`, plan:
   `docs/superpowers/plans/2026-12-27-word-lyrics.md`.
6. Flood as default, the rest of `API.md`, README with new pictures, more example
   themes (Sidecar, Songbook, Marquee). Two pull requests: examples and
   reference first, then the switch with its note and the texts that depend on
   it. Both are built. Plan: `docs/superpowers/plans/2026-12-28-flood-default.md`.

## How we know it works

- **Glass is the old look.** For 960 × 600, 1080 × 720 and 1920 × 1080 the grid
  gives the same rectangles as today's code, to the point. Screenshots of the
  demo mode before and after are compared by eye.
- **Old themes.** The three files in `examples/themes/` give exactly the colours
  they give today.
- **Grid.** Tests for sizes, spans, groups, narrow drawings, areas that are not
  rectangles, unknown names, wide and low windows such as 1800 × 640, and windows
  down to 480 × 300 points.
- **Broken files.** Random and cut-off input never crashes the reader, and paths
  in font names are refused.
- **Lyrics.** Every line reaches the playhead at its start. With word times, no
  two words overlap, all widths stay within 0.85 to 1.3, and the order is kept.
- **Nothing lost.** A list of all functions in today's header, library, player bar
  and full-screen player is worked through in Flood with the demo mode's clicks.
- **CPU.** The measurement described under "Motion and CPU", plus a count of the
  frames drawn while paused and while the window is on another workspace.
- The existing tests, clippy and `nix flake check` pass on every step.

## Left to the builder

- Names of types and functions, and how the elements get their data from `App`.
- The exact curves for easing and smoothing, as long as the times above hold.
- How pages with tiles (home, artist, search) look in two colours, within the
  rules above: covers keep their colours, everything else is text.
- Icons, wording of messages, and the order of the new settings.
