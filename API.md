# Oxytide API

Everything you need to make **themes** for Oxytide and to read what it plays from other programs.

- [Themes](#themes): small text files, no code. A [whole design](#whole-designs) arranges everything itself, a [colour theme](#colour-themes) takes five minutes.
- [Overlay themes](#overlay-themes): the look of the stream overlay, one CSS file each.
- [Overlay API](#overlay-api): what plays now and next, and the lyrics, as JSON from a small local web server, for stream overlays and other tools.

Example themes to copy from are in [`examples/themes/`](examples/themes/).

| File | Kind | What it shows |
|------|------|---------------|
| [`board.toml`](examples/themes/board.toml) | Whole design | Fixed colours on light paper, square corners, a large title, only the line of the lyrics that is being sung, and drawings for both views and for narrow windows |
| [`sidecar.toml`](examples/themes/sidecar.toml) | Whole design | The colours of Glass, the built-in look of dark glass over the cover, in another arrangement, with the player stacked in a column and a bar that only narrow windows have |
| [`songbook.toml`](examples/themes/songbook.toml) | Whole design | A light theme that follows the cover, with the lyrics beside the page and the playhead of the timeline in the middle |
| [`marquee.toml`](examples/themes/marquee.toml) | Whole design | The large type of Flood, the built-in look where a colour floods the window as the song plays, without that flood. It is for graphics drivers that cannot draw Flood. The full-screen player shows only the line being sung. |
| [`midnight.toml`](examples/themes/midnight.toml) | Colour theme | An accent, a tint for the glass and a background in cool blue |
| [`sunset.toml`](examples/themes/sunset.toml) | Colour theme | The same three in warm orange and rose |
| [`cover-with-blue-fallback.toml`](examples/themes/cover-with-blue-fallback.toml) | Colour theme | `follow_cover`: the colours of the song, and blue when there is nothing to follow |

---

## Themes

A theme is one `.toml` file. It cannot run anything, reach the network or read files outside the themes folder. There are two kinds:

- A [whole design](#whole-designs) says `format = 2`. It decides where everything goes, and with which colours, fonts and corners.
- A [colour theme](#colour-themes) has no `format`. It changes a few colours and keeps the arrangement of Glass, one of the two built-in looks.

### Where it goes

| System  | Folder                                              |
|---------|-----------------------------------------------------|
| Linux   | `~/.config/oxytide/themes/`                       |
| Windows | `%APPDATA%\oxytide\themes\`                       |
| macOS   | `~/Library/Application Support/oxytide/themes/`   |

The file name without `.toml` is the theme's id. It can have up to 40 small letters, digits, `-` and `_`.

### Which look is shown

- If you have not picked a theme, Oxytide shows Flood.
- Flood needs OpenGL 3.3 or OpenGL ES 3.0. Without it, Flood looks like Glass, and the theme picker says so.
- If the file of the theme you picked is gone or cannot be used when Oxytide starts, you see Glass until the file is right again.

### Your first change

1. Open *Settings → Appearance* and press *Copy this theme*. Oxytide writes a copy of the theme in use into the themes folder, picks it and opens the folder. If you have not picked a theme, the file is `flood-copy.toml`.
2. Open the file in a text editor, find `radius = 0` under `[shape]` and make it `radius = 12`.
3. Save. Within about two seconds, the buttons in Oxytide have round corners.

If you use Glass, or Flood looks like Glass on your computer, the file is `glass-copy.toml`. It says `radius = 16`, and `radius = 0` makes the corners square.

Oxytide looks at the theme in use, and at its fonts, once a second while its window is visible. If a change cannot be used, the last good design stays and a message names the line and the reason. The theme picker shows both until the file is right again. After a restart there is no last good design, so Oxytide shows Glass until then.

After you add a file yourself, press *Reload* and pick the theme.

---

## Whole designs

This is a complete theme. The cover, the song and the library are on the left, and the page has the rest:

```toml
format = 2
name = "Side by side"
description = "The song and the library on the left, the page on the right."

[colors]
source = "cover"          # follow the cover of the song
recipe = "duo"            # make everything from three colours
dark = "#12161c"          # these three are for grey covers
mid = "#46708a"
light = "#dbe6ec"

[shape]
radius = 6
gap = 16                  # between the columns and rows of [main]
border = 0

[main]
background = "dark"
padding = 16
columns = [260, "1fr"]
rows = [44, "1fr"]
layout = """
side tools
side content
"""

[main.side]
columns = ["1fr"]
rows = [260, "auto", "auto", 42, 20, "1fr"]
row_gap = 8
layout = """
cover
title
artist
controls
seek
nav
"""

[main.title]
size = 20

[main.controls]
buttons = ["previous", "play", "next", "like"]

[main.tools]
columns = ["1fr", 44]
column_gap = 8
rows = ["1fr"]
layout = "search settings"
```

It has no `[detail]`, so its full-screen player is the one from Glass, in the colours of this theme. [`examples/themes/board.toml`](examples/themes/board.toml) is a longer example that draws both views.

`name` is required. If `[colors]`, `[shape]`, `[main]` or `[detail]` is missing, that whole section comes from Glass. To build on Flood, pick Flood and press *Copy this theme*. A missing `[fonts]` is the default font, a missing `[motion]` is `amount = 1`. A `[main]` or `[detail]` that is there needs a `layout`. Everything else has a default.

| Key | What it is |
|-----|------------|
| `format` | `2` |
| `name` | The name in the picker, up to 40 characters. The rest of a longer one is cut off. |
| `author` | Optional, up to 60 characters, shown when the mouse is over the name. |
| `description` | Optional, up to 200 characters, shown in the same place. |
| `colors` | [The colours](#colours) |
| `fonts` | [The fonts](#fonts) |
| `shape` | [Corners, gaps and borders](#shape) |
| `motion` | `amount`: how much the front of [the flood](#the-flood), the [relief and the timeline](#relief-and-timeline) move with the music, from 0 to 1. `1` if left out. |
| `main` | The main view |
| `detail` | The detail view, which is the full-screen player |

A `[motion]` section like this one halves how far the front of the flood, the blocks of the relief and the waveform of the timeline move with the music:

```toml
[motion]
amount = 0.5
```

### The drawing

`layout` is a drawing of the view. Each line is a row and each word is a cell:

```text
player player player
page   queue  nav
```

- Every row has the same number of cells.
- A name in neighbouring cells makes one larger area, which has to be a rectangle. A `.` is an empty cell.
- `columns` and `rows` have one size for each column and row. Without them, all get the same share of the room.
- A name from the table of [elements](#elements) draws that element. Its options go into a section with its name, such as `[main.title]`.
- Any other name is a **group**: a drawing inside the drawing. It needs a section with a `layout` of its own, such as `[main.player]`. The section always starts with the view, also for a group inside another group. A group can have a background and padding, which makes it a card. Groups can be three deep.
- A name can be in a view once. To draw an element twice, add a word after a hyphen: `cover-large` is another `cover`, with its options in `[detail.cover-large]`. That also means that a group cannot have a name like `cover-box`. Only `content`, `relief`, `timeline` and `levels` cannot be drawn twice.

Names have small letters, digits, `-` and `_`, and start with a letter. These keys cannot be names of groups: `layout`, `columns`, `rows`, `column_gap`, `row_gap`, `narrow`, `background`, `radius`, `border`, `border_color`, `padding`, `align`, `valign`, `click`, `drag`, `color`, `font` and `size`.

Some elements share their state. Two `lyrics`, `tabs` or `close` always show the same thing, and two `nav` fold together. The tab that is chosen in `[detail]` also applies to `lyrics` in `[main]`.

| Key | What it is | If left out |
|-----|------------|-------------|
| `layout` | The drawing | The file is refused. |
| `columns` | A list with the width of each column | `"1fr"` for each |
| `rows` | A list with the height of each row | `"1fr"` for each |
| `column_gap` | The room between columns, as a length | `gap` from `[shape]` in `[main]` and `[detail]`, 0 in a group |
| `row_gap` | The room between rows, as a length | The same |
| `rows_scrolled` | Only for a group in `[main]`: the height of each row while the page is scrolled, see [Rows that make room](#rows-that-make-room) | The rows keep their height. |

`[main]` and `[detail]` also take these:

| Key | What it is | If left out |
|-----|------------|-------------|
| `background` | A [colour](#colours), `"cover"` (the blurred cover) or `"fluid"` (slowly drifting colours). With `source = "fixed"` both are made from the theme's colours, without the cover. `"flood"` is for `[main]` with `recipe = "duo"`, see [The flood](#the-flood). | `"cover"` |
| `padding` | The room between the edges of the window and the drawing | `0` |
| `align`, `valign` | Where the drawing lies if it is smaller than the window: `"start"`, `"center"` or `"end"` | `"start"` |
| `narrow` | [Other drawings for narrow windows](#small-windows) | None |

### Sizes

A length is a number of points, `vw`, `vh` or `%`. Columns and rows can have all of these sizes:

| Size | Meaning |
|------|---------|
| `184` or `"184"` | Points. A point is one pixel if neither the screen nor the interface size in the settings is scaled. |
| `"20vw"`, `"20vh"` | Per cent of the window's width or height |
| `"42%"` | Per cent of the room inside the drawing that it is in |
| `"1fr"` | A share of what is left. `"2fr"` gets twice as much as `"1fr"`. |
| `"auto"` | As large as what is in it |
| `"auto(cover-large)"` | As large as this one element or group of the same drawing, whatever else is there |
| `"clamp(280, 42%, 560)"` | The smallest, the wanted and the largest length |

A number can have decimals, such as `12.5` or `"2.5vh"`. It cannot be negative, and the number before `fr` has to be above 0. `clamp()` takes three lengths, the smallest first, then the wanted one, then the largest. Their units can differ. If the first and the last have the same unit, the first cannot be the larger one. With different units they can cross in some window, and then the smallest counts.

`auto` is useful for text, and for things that come and go. An `auto` column with nothing in it takes no room, and neither does the gap beside it. That is how a closed queue disappears. Three rules are easy to miss:

- `auto` measures only what lies alone in its column or row. A title that spans three columns makes none of them wider.
- In an `auto` row, a group with an `fr` row takes all the room that is left, and everything else has to shrink. Rows that you leave out are `"1fr"`, so a group in an `auto` row needs `rows` of its own, such as `rows = ["auto", "auto"]`. The same goes for columns. Oxytide warns you if they are missing.
- `auto` columns get their room from left to right. With `columns = ["auto", "1fr", "auto"]`, a long title in the first column leaves almost nothing for the other two. Put the title into the `fr` column.

`content`, `relief`, `timeline`, the column of `lyrics` and a `cover` without a `size` take all the room that they get. `search` and `seek` do so in width, `nav` and `queue` in height. Give their column or row `fr` or a fixed size. The same goes for a group with one of them in it, or with a text that has `size = "fit"`.

### Rows that make room

A group in `[main]` can have lower rows while the page is scrolled, so that a list has more room:

```toml
[main.foot]
rows          = ["22vh", "24", "48"]
rows_scrolled = ["6vh",  "24", "48"]
```

- `rows_scrolled` has as many entries as `rows`, and `rows` has to be in the same section.
- A row that changes needs a size in points, `vw` or `vh` in both lists, or a `clamp` of such sizes. The entry of a row that stays as it is can be anything, but it has to be the same in both lists.
- A row never gets higher. Where the scrolled size is the larger one, the row keeps its own.
- With `0` a row goes away. The gap beside the group stays, even if all of its rows are gone.
- The page and the play button need [enough room](#problems-and-limits) in the scrolled rows too.
- Put the group below the page. Then only the lower edge of the page moves, and the list stays where it is. A group above the page would push the list up and down. Oxytide does not check this.
- `rows_scrolled` is not a reserved word, so a group can have that name.

What counts is how far the page is scrolled, or the wall of covers while that is open. Menus, the playlists in `nav` and the queue do not count.

- The rows get lower when the page is scrolled by more than 24 points, and higher again when it is less than 1 point from its top. In between, nothing changes.
- In a short list the rows keep their height. They only get lower if the page can still be scrolled by at least 24 points afterwards.
- The change takes a quarter of a second, with Motion on Calm too. In a window that nobody sees it happens at once.
- What stands in the rows moves with them. Text with `size = "fit"` is [scaled](#large-text) on the way.

### Small windows

`[[main.narrow]]` and `[[detail.narrow]]` give another drawing to narrow windows. A view can have eight of them.

```toml
[[main.narrow]]
below = 900
columns = ["1fr", "auto"]
layout = """
player player
page   queue
"""
```

| Key | What it is | If left out |
|-----|------------|-------------|
| `below` | The drawing is for windows narrower than this, from 1 to 10,000 points. If several fit, the smallest counts. | The file is refused. |
| `layout`, `columns`, `rows` | As above | Taken from the main drawing |

The groups and all other keys are the same as in the wide drawing. A `layout` with another number of columns or rows needs its own `columns` or `rows`.

If the sizes of a drawing need more room than there is, they shrink together, so nothing ends up outside the window. In windows that are too small for a design, the fixed sizes, gaps and padding shrink further, so that the page and the play button keep their room. The page keeps 240 × 240 points, or half the window if that is less. The built-in Glass and colour themes never do this. A copy of Glass does, so the two can look different in a small window.

If `controls` gets too narrow, its last buttons move into a "…" menu.

### Elements

| Name | Where | Options | What it is |
|------|-------|---------|------------|
| `content` | main, required | `rows`, `size` | The page: home, search, a playlist, an artist |
| `nav` | main | `style`, `show` | Home and the library. It is 56 points wide, or 220 with the names, plus its `padding`, so it suits an `auto` column. With `style = "text"` it is 190 wide. |
| `home` | both | | The button for the home page, 44 × 44 |
| `search` | both | | The search field, 44 high |
| `settings` | both | | The button for the settings menu, 44 × 44 |
| `cover` | both | `size`, `effects` | The cover. It is always a square. |
| `title` | both | | The title. A click on it opens the album. |
| `artist` | both | | The artists, at least 30 high unless the `size` is `"fit"`. A click on one opens their page. |
| `time` | both | `follow` | The position and the length, such as `1:12 / 3:40` |
| `status` | both | `show` | Small notes about the song. It takes no room in an `auto` row while there is nothing to say. |
| `controls` | both, required in main | `buttons`, `style` | The buttons for the player, 42 high |
| `seek` | both | `style` | The seek bar with its times, 20 high, or a thin line across the window, 24 high |
| `lyrics` | both | `style` | The lyrics |
| `queue` | both | | The queue, or the jam. It is 310 points wide while it is open, plus its `padding`, and takes no room in an `auto` column while it is closed. |
| `relief` | detail | | The cover as a field of blocks that move with the music. A click on it plays or pauses. On *Queue* it is a row of covers that plays and removes the songs of the queue. See [Relief and timeline](#relief-and-timeline). |
| `timeline` | detail | `playhead` | The waveforms of the songs in the queue on one time axis, with the lyrics. A click or a drag seeks. It needs `levels` in the same drawing. |
| `levels` | detail | | The switch between *Queue*, *Song* and *Lyrics* for the zoom of the `timeline`, 38 high. It suits an `auto` column. |
| `tabs` | detail | `style` | The switch between lyrics and credits. In a view with `levels`, the lyrics are called *Full lyrics*. |
| `close` | detail | | The button that closes the detail view, 38 × 38 |

`[main]` also needs `nav` or `settings`, because one of them has to lead to the settings. A `nav` whose `show` has no `"settings"` does not count.

While the wall of playlists, mixes or artists is open, `title` shows the name of what is under the mouse, and `artist` its number of songs. TIDAL gives no number for a mix, so `artist` shows its description instead, the text below the mix on Home. For an artist, `artist` shows nothing.

The options and their values. A list can have each word only once.

| Element | Option | Values | If left out |
|---------|--------|--------|-------------|
| `content` | `rows` | `"text"`: song rows as in Glass. `"covers"`: lower rows with smaller covers. | `"text"` |
| `content` | `size` | The size of the page's name, from 1 to 64 points. With a `size`, the pages also adapt when their area is narrow. | 25 points |
| `nav` | `style` | `"covers"`: the library with its covers. `"text"`: words, without covers or icons. | `"covers"` |
| `nav` | `show` | A list of `"home"`, `"search"`, `"playlists"`, `"mixes"`, `"artists"`, `"settings"` and `"library"`, in the order you want. `"playlists"` opens the library as a wall of covers over the page, with the `cover` and `lyrics` beside it if they fit under it whole. `"mixes"` opens the same wall with the mixes of Home, and `"artists"` with round pictures of the artists you follow. `"library"` is the names of the playlists, as many as there is room for; the rest scroll. Only for `style = "text"`. | `["home", "search", "playlists", "settings", "library"]` |
| `time` | `follow` | `"flood"`: the time moves with the front of [the flood](#the-flood), inside its area | It stays in its place |
| `cover` | `size` | The longest side: a length or a `clamp`. `%` is of the smaller side of its area. It never gets larger than its area. | As large as its area |
| `cover` | `effects` | `true`: the cover tilts towards the mouse, has a reflection and changes with an effect. Only the first such cover in a view gets this. | `false` |
| `status` | `show` | A list of `"quality"`, `"rate"`, `"crossfade"` and `"jam"`, in the order you want. `"rate"` is the sample rate of the song, and after an arrow the one Oxytide converts it to, if it does. `"crossfade"` is the length of the crossfade, or `MIX` if songs are mixed. | `["crossfade", "jam"]` |
| `controls` | `buttons` | A list of `"shuffle"`, `"previous"`, `"play"`, `"next"`, `"repeat"`, `"like"`, `"volume"`, `"queue"` and `"detail"`, in the order you want. `"detail"` opens the full-screen player, and closes it in `[detail]`. Without room for all of them, the last ones go into the "…" menu. `"detail"` is left out instead if all others fit without it and a click on an area with `click = "detail"` opens the full-screen player. | `["shuffle", "previous", "play", "next", "repeat"]` |
| `controls` | `style` | `"round"`: round buttons as in Glass. `"plain"`: only the icons, 21 points large in fields of 42. | `"round"` |
| `seek` | `style` | `"bar"`: the bar with its two times. `"line"`: a thin line across the whole window, see [The flood](#the-flood). | `"bar"` |
| `lyrics` | `style` | `"column"`: all lyrics, scrolling along. `"line"`: only the line that is sung, in as many rows as fit, and nothing while nobody sings. An `auto` row asks for two rows at most. | `"column"` |
| `timeline` | `playhead` | Where the playhead stands on *Song* and *Lyrics*, while the waveform moves under it, as a share of the timeline's width from `"20%"` to `"50%"` | `"34%"` |
| `tabs` | `style` | `"switch"`: changes what the `lyrics` beside it show. `"drawer"`: opens lyrics or credits in a drawer at the right edge. | `"switch"` |

### Keys for every element and group

| Key | What it is | If left out |
|-----|------------|-------------|
| `background` | A [colour](#colours) for the area | None |
| `radius` | How round the corners are, from 0 to 64. Needs a `background`, except on a `cover`. | `radius` from `[shape]` |
| `border` | The width of the border, from 0 to 8. Needs a `background`. It is painted inside the area, over the `padding`, and takes no room of its own. | `border` from `[shape]` |
| `border_color` | The colour of the border. Needs a `background`. | `edge` |
| `padding` | The room inside the area: one length, two (top and bottom, sides) or four (top, right, bottom, left) | `0` |
| `align` | `"start"` (left), `"center"` or `"end"` (right) | `"start"` |
| `valign` | `"start"` (top), `"center"` or `"end"` (bottom) | `"center"` for an element, `"start"` for a group |
| `click` | What a click on a free spot does: `"detail"` opens or closes the detail view, `"play"` plays or pauses, `"none"` does nothing | What the group around it does |
| `drag` | `"seek"`: dragging moves through the song, and the width of the window is the whole song. `"none"`: nothing. | What the group around it does |

Buttons always win over `click` and `drag`. A link wins the click, but a drag that starts on the title, an artist or the note of a jam seeks. In `[main]`, two things open the detail view without being told to: the outermost group around `controls`, and `cover`. A `click` on them, or on a group around them, takes the place of that.

These keys are only for elements:

| Key | What it is | If left out |
|-----|------------|-------------|
| `color` | The [colour](#colours) of text and icons. Not for `cover`. | `text`, and `text_dim` or `accent` for smaller things |
| `font` | `"text"`, `"strong"` or `"display"`, see [Fonts](#fonts). Only for `title`, `artist`, `time`, `status` and `lyrics` with `style = "line"`. | `"strong"` for `title` and `lyrics`, otherwise `"text"` |
| `size` | The text size from 1 to 400 points, for the same elements. `"fit"` is for `title`, `artist` and `time` only. | `title` 15, `artist` 13, `time` 11.5, `status` 10.5, `lyrics` 15 |

### Large text

`size = "fit"` makes a text as large as its area allows, from 12 to 400 points in steps of 4. Its column and row cannot be `auto`, because then each would ask the other for its size.

- A view can have two different pairs of font and size above 100 points. Every element with `"fit"` counts as one, even if it ends up smaller.
- Graphics cards have limited room for letters. If large text needs more than there is, the largest sizes get smaller until everything fits. This mostly happens on screens with a high resolution.
- Large text can get smaller once during a song, when its lyrics arrive. From then on it keeps its size, whichever line is sung.
- While the rows of [`rows_scrolled`](#rows-that-make-room) move, a text with `"fit"` is laid out as large as at rest and only drawn smaller. It gets a size of its own when they stand still.
- Sizes that round to the same number of pixels, such as `13` and `13.4` on many screens, get the same line height.

### Shape

| Key | What it is | If left out |
|-----|------------|-------------|
| `radius` | How round corners are, from 0 to 64. Buttons, fields and covers in lists follow it in proportion: 16 looks like Glass, 0 is square. | `16` |
| `gap` | The room between the columns and rows of `[main]` and `[detail]`, from 0 to 64 | `12` |
| `border` | The width of the lines around cards and controls, from 0 to 8 | `1` |

```toml
[shape]
radius = 4
gap = 8
border = 1
```

A view that your file leaves out comes from Glass with the corners, gaps and borders that Glass gives its cards. `radius = 0` therefore leaves the cards and the large cover in the full-screen player round until your file has its own `[detail]`.

### Colours

| Key | What it is | If left out |
|-----|------------|-------------|
| `source` | `"cover"`: the colours follow the cover of the song. `"fixed"`: always the colours in the file. | `"cover"` |
| `recipe` | `"duo"`: everything is made from three colours. `"glass"`: the way Glass does it, with an accent on dark glass. | `"glass"` |

A colour is written `"#rgb"` or `"#rrggbb"`. Outside `[colors]`, it can also be the name of any role below, such as `background = "panel"`. With `duo` there are also `"dark"`, `"mid"` and `"light"`. An opacity can follow: `"light 80%"` or `"#a6e3a1 50%"`.

#### The recipe `duo`

It takes these colours, written with `#`:

| Key | What it is | If left out |
|-----|------------|-------------|
| `dark` | The ground | Required with `"fixed"`, otherwise a dark violet |
| `mid` | A colour between the two | Halfway between `dark` and `light`, or another violet if the file has neither |
| `light` | Text and icons | Required with `"fixed"`, otherwise a light violet |

For a light theme, make `dark` the lighter one. It stays a light theme when its colours come from the cover. With `"cover"`, the three colours in the file are used for grey covers, when nothing plays, and when *Match the interface to the cover* is off in the settings.

Each role below can be set in `[colors]` too, either with `#` or as `dark`, `mid` or `light` with an opacity. Each default comes from the three colours and never from another role: after `accent = "mid"`, `accent_dim` is still made from `light`.

```toml
[colors]
source = "fixed"          # the cover changes nothing
recipe = "duo"
dark = "#14161a"
mid = "#c08a4e"
light = "#ece6da"
accent = "mid"
```

| Role | What it is for | Default with `duo` |
|------|----------------|--------------------|
| `background` | The ground behind everything | `dark` |
| `text` | Text, and the play button | `light` |
| `text_dim` | Less important text, such as artists | `light 80%` |
| `text_weak` | Hints | `light 60%` |
| `accent` | What is active, such as the song that plays and switches that are on | `light` |
| `accent_dim` | The ground of selected text, and of the open playlist in the library | `light 27%` |
| `on_accent` | Text and icons on the accent | `dark` |
| `panel` | Panels | `dark` |
| `panel_clear` | Panels that let more of the background through | `dark 60%` |
| `panel_solid` | Menus, dialogs and drawers, always opaque | `dark` |
| `card` | Cards, and rows under the mouse | `light 6%` |
| `card_hover` | Buttons under the mouse | `light 12%` |
| `line` | Lines, and the part of a song that is still to come | `light 14%` |
| `edge` | The border of cards and controls | `light 16%` |
| `glare` | The colour that controls are mixed with to stand out from the ground | `light` |
| `menu_edge` | The border of a button while its menu is open | `light 30%` |
| `code_ground` | The ground of code in release notes | `light 8%` |
| `sign_in_text` | The label of the sign-in button | `dark` |
| `danger` | Errors, and buttons that delete | `#f38ba8` |
| `warn` | Warnings | `#f9e2af` |
| `ok` | Things that worked | `#a6e3a1` |

#### The recipe `glass`

Its panels are always dark. The roles have the values of Glass and cannot be set, but their names work everywhere outside `[colors]`. It takes these keys, with the meaning that they have in a [colour theme](#colour-themes):

| Key | What it is | If left out |
|-----|------------|-------------|
| `accent` | The accent colour, written with `#` | The green of Glass. Required with `"fixed"` or with one of the other three. |
| `panel` | The tint of the panels, written with `#` | A very dark version of the accent |
| `wallpaper` | A list of one to three colours for the soft background | Made from the accent |
| `light` | How bright the background is, from 0 to 1. On a bright one, the panels are more opaque. | Worked out from the wallpaper |

#### What is corrected

If text has a contrast of less than 4.5 to the ground below it, Oxytide moves its colour towards black or white. A translucent background gets more opaque if no text colour could be read on it, and lines that could not be seen get stronger. So a colour on the screen can differ a little from the one in your file.

With `glass`, this happens on every ground that has a colour of your own: one written with `#`, a role with an opacity, such as `"panel 50%"`, or a role that Glass does not use as a ground, such as `"accent"` or `"text"`. Its own grounds are the cover, `background`, `panel`, `panel_clear`, `panel_solid`, `card`, `card_hover` and `code_ground`. There Glass keeps its colours, unless a colour of yours shines through, and corrects only a `color` of your own.

### Fonts

```toml
[fonts]
text = { family = "Inter-Regular.ttf" }
strong = { family = "Onest", weight = 600 }
display = { family = "Default" }
```

Oxytide comes with two fonts: `"Unbounded"` in the weight 700, and `"Onest"` in 400, 600 and 700. They need no file.

| Key | What it is |
|-----|------------|
| `text` | Normal text |
| `strong` | Bold text, such as the title of the song |
| `display` | Headings, and the large title in Glass |
| `family` | `"Default"`, `"Unbounded"`, `"Onest"`, or the name of a `.ttf` or `.otf` file in the themes folder, without a path. Required for each font. |
| `weight` | From 1 to 1000, `400` if left out. For the fonts that come with Oxytide, it picks the closest weight there is. It does nothing for `"Default"`, which has one weight. It does nothing for a file either, so use one file per weight. A variable font is drawn in its default weight. |

`400` is the default for `strong` and `display` too, so `strong = { family = "Onest" }` is not bold. Write the weight, such as `weight = 600`.

A file has to be in the themes folder. A link that leads out of it is refused, so that a theme cannot make Oxytide read other files.

If a font cannot be used, Oxytide takes the default font and the theme picker says why. This is the case for files over 5 MB, damaged files, collections (`.ttc`), and fonts with extremely large, high or complicated letters. If at most 16 letters are the problem, Oxytide uses the font without them, and the picker names the first four. It never leaves out letters that it writes itself, such as A to Z: if one of those is far too large, it refuses the whole font. Letters that a font does not have come from the default font, and so do the icons. The same goes for letters, digits and ASCII signs that are empty in the font, so that nothing of them can be seen. The picker names them if Oxytide writes one of them itself, or if there are more than 16. If the letters do not fit into the memory that the graphics card has for them, that screen gets the default font as well.

### The flood

With `background = "flood"`, the main view has two colours: `dark` for the ground, and `light` for text and icons. A flood of `light` comes in from the left edge. Its front stands at the playing position, so at half of the song, half of the window is flooded. In the flood the two colours are swapped. Covers keep their colours.

This is a small complete theme with a flood:

```toml
format = 2
name = "High tide"
description = "The song floods the window, with the menu on the left."

[colors]
source = "cover"
recipe = "duo"            # the flood needs this recipe
dark = "#0f2027"
mid = "#3c6e71"
light = "#d9f0ee"

[fonts]
text = { family = "Onest", weight = 400 }
strong = { family = "Onest", weight = 700 }
display = { family = "Unbounded", weight = 700 }

[shape]
radius = 0
gap = 0
border = 0

[motion]
amount = 0.6              # 0 is a straight front, 1 is what Flood has

[main]
background = "flood"
padding = 24
columns = [190, "1fr"]
rows = ["1fr", "auto"]
column_gap = 32
layout = """
nav  content
foot foot
"""

[main.nav]
style = "text"
show = ["home", "search", "playlists", "settings", "library"]

[main.content]
rows = "covers"
size = 34

[main.foot]
drag = "seek"
columns = ["1fr", "auto"]
rows = ["18vh", 48]
column_gap = 16
layout = """
title title
time  controls
"""

[main.title]
font = "display"
size = "fit"

[main.time]
size = 18
follow = "flood"          # moves with the front, inside its column

[main.controls]
style = "plain"
```

[`src/theme/flood.toml`](src/theme/flood.toml) is the built-in Flood, with a cover, lyrics, a detail view of its own and drawings for narrow windows.

- The flood is only for `[main]` and needs `recipe = "duo"`.
- Everything in the view except covers is `dark`, `light` or a mix of the two. Your other colours are moved to the nearest mix, and `danger`, `warn` and `ok` become `light`. Menus, dialogs and drawers keep the colours from your file.
- Text needs a contrast of 4.5 on both sides of the front. If `dark` and `light` are too close for that, Oxytide moves `light` away from `dark`.
- `amount` in `[motion]` is how far the front moves with the music. The front is always straight when *Motion* is set to *Calm* in the settings, whatever the theme says.
- `follow = "flood"` lets the `time` move with the front inside its cell, so give it a wide one, such as a `"1fr"` column.
- `drag = "seek"` suits a flood, because the front follows the mouse.
- A `seek` with `style = "line"` shows the front as a place in the song. The line runs from one edge of the window to the other, whatever the padding: its area only says how high it lies, and the line is 7 points below the top of that. A click anywhere on it jumps there, and a drag takes the place under the pointer. While the pointer is over the line, or in the area around it with `drag = "seek"`, a handle marks the place in the song and a tick the time under the pointer. What stands beside the line at the same height keeps its clicks. A `title` with `size = "fit"` in the same drawing is not underlined under the mouse, because that would look like a second line. The line also works without a flood.
- `effects` on a `cover` in `[main]` does nothing here, and animated covers stand still.
- Covers with round corners show a thin dark line at the corners inside the flood. With `radius = 0` there is none.
- The flood needs OpenGL 3.3 or OpenGL ES 3.0. Without it, the built-in Flood looks like Glass, and a theme of your own has `dark` as a plain ground. The theme picker says so.

### Relief and timeline

`relief`, `timeline` and `levels` make a detail view that moves with the music:

```toml
[detail]
padding = ["4vh", "3.2vw"]
columns = ["1fr", "auto", "auto"]
rows = [48, "1fr", "27vh", 60]
layout = """
title    levels   close
relief   relief   relief
timeline timeline timeline
controls controls controls
"""

[detail.timeline]
playhead = "40%"
```

Each of the three can be in a drawing once, groups included, and only in `[detail]`. A narrow drawing is a drawing of its own. A `timeline` needs `levels` in the same drawing. A `relief` and `levels` need nothing else, but `levels` shows nothing without a `timeline`.

A file that breaks one of these rules is refused, with the line and the reason:

```text
"relief-2" is a second "relief", one is allowed
"relief" has no place in [main]
a "timeline" needs "levels" in the same drawing
"playhead" must be a share of the width from "20%" to "50%", such as "34%"
```

The `relief`'s cover takes clicks, and on *Queue* its row of covers takes clicks, drags and a sideways wheel across the whole width of the window. The `timeline` takes clicks, drags and the wheel. `click` and `drag` of a group around them do nothing there.

#### Where the relief stands

The cover of a `relief` is placed by the window, not by its area. On *Song* and *Lyrics* it is centred from left to right, with its middle 36.5 % of the window's height from the top. Its side is 57 % of the window's height or 42 % of its width, whichever is less, and a little smaller when paused. The covers of the songs before and after stand left and right of it, mostly outside the window. On *Queue* each cover stands over its song on the timeline, with its middle 45 % from the top, and is at most 34 % of the window's height wide.

So give a `relief` the whole width, with other elements only above and below. In a short row at the top it reaches down into the rows below and lies partly under them. Beside another element it can lie partly under that one. It is drawn below the rest of the view.

The cover stays below the top of its area. In a window that is too low for it, it moves down, gets smaller and its blocks rise less.

The relief is made from the still cover. Animated covers stand still in a view with a relief, unless a `cover` with `effects` or a background made from the cover shows them. A card or driver without OpenGL 3.3 or OpenGL ES 3.0 shows the flat cover instead, and flat covers on *Queue*.

#### The timeline

- The waveform is in the middle of its area, from top to bottom. It is at most 27 % of the window's height, and 21 % on *Queue*, so a row of `"27vh"` is as much as it can use. In a lower area it takes the whole height.
- The playhead, the time beside it and the titles on *Queue* can reach up to 24 points above and below the area.
- Where only padding lies left or right of it, the timeline draws to the window's edge. A `background` on the timeline, or on a group around it, ends it there.
- On *Queue* the row of songs starts and ends at least 3.2 % of the window's width from its edges. Padding that is already there counts towards that.
- *Clear* stands at the right end of that row, above the waveform. When no song is to come, "No more tracks in the queue." stands behind the current song, or in place of *Clear* if there is no room.
- Titles that do not fit are cut with "…". A title with room for fewer than three letters is left out.
- With `recipe = "duo"` the current song is `light` and the others are `mid`. With `"glass"` they are `accent` and `text_dim`.

In a theme with `background = "flood"` in `[main]`, a detail view with a `relief` or a `timeline` opens from the front of the flood, as in Flood. If Oxytide cannot do that on your graphics card, the view fades in and closes at once. In other themes it opens as before.

### The detail view of Flood

Flood's full-screen player opens from the front of the flood. The front opens to both sides, the new view shows between the two edges, and the front becomes the playhead of the timeline. Closing runs the same way back. The title and artist, *Full lyrics*, *Credits*, the zoom levels and the close button are at the top, the cover as a relief is below them, then the timeline, and the buttons of the player are at the bottom.

The timeline has three zoom levels:

| Level | What it shows | Playhead |
|-------|---------------|----------|
| *Queue* | About nine songs, from the one before the current one, each as wide as it is long, with its cover above and its title below | Moves along, the songs stand still |
| *Song* | The current song across 80 % of the width, with its neighbours at the ends | Stays at 34 % of the width |
| *Lyrics* | A few seconds, with the lyrics in the waveform | Stays at 34 % of the width |

- The view opens on *Lyrics* if the song has timed lyrics, otherwise on *Song*. This is decided again at each new song until you pick a level, which then stays while the view is open. Without timed lyrics *Lyrics* is greyed out.
- The mouse wheel over the timeline zooms between the levels, and turning it up zooms in. With Ctrl or Alt held it does nothing. Turned sideways, or with Shift held, it moves the row on *Queue*.
- A click on the waveform jumps there. A click on another song plays it from that place. In a jam, the jump is for everyone.
- Dragging goes through the queue, and the music jumps when you let go. On *Song* and *Lyrics* you pull the waveform along under the playhead. On *Queue* the playhead follows the mouse. Esc during a drag gives it up.
- On *Queue* a click on a cover plays its song, and a click on the current one pauses. Pointing at another cover shows the title, the artist, in a jam who added the song, and a button that removes it. A double-click plays the song too. The covers close up after a removal, so a click at the same place can remove the next song, but plays or pauses nothing until the pointer has moved. *Clear* removes every song to come.
- Dragging the covers on *Queue* moves the row, as far as the 150th song to come. It stays there for four seconds after the pointer last moved over the view, then glides back.
- The queue button opens the view on *Queue*. Pressed again, it goes back to the level from before. *Queue* in the "…" menu does the same. From the keyboard both open the queue in the drawer, where Tab reaches every song.
- On *Song* and *Lyrics* a click on the cover plays or pauses. A click on the title opens the album, a right click on it the song's menu, and a click on an artist their page.
- The keys are the same as everywhere. Esc or F closes the view, and no key picks a level.
- *Settings* in the "…" menu leads to the settings, Home, *Playlists*, *Mixes*, *Artists* and *Search*. In windows narrower than 900 points, *Full lyrics* and *Credits* are in that menu too, and below 640 the artist is left out.
- To open the view, click the button with the two arrows, the player at the bottom or the cover, or press F. Windows narrower than 782 points have no room for the button. Below 701 points there is a "…" menu, and it has *Full-screen player* in it. The close button, Esc and F close it, also while it is still opening.

With *Motion* set to *Calm* in the settings, the front is straight, the blocks of the relief stay low and do not sway, and the waveform does not jump with the beat. The cover still turns with the mouse, the timeline still runs, and the view still opens from the front.

*Cover moves with the music* in the settings lays the cover of a `relief` flat for good, as in a pause. The covers beside it, the timeline and the lyrics go on as before. The switch is there only if the theme has a `relief`.

The timeline shows the waveform of the whole song, also of songs you have never heard. For that, Oxytide loads the current song and the next one a second time in the lowest quality, about 3 MB each, measures how loud they are and throws the audio away. This happens in any view with a `timeline`, but only while you can see it. (While songs are mixed it always happens, because Mix needs the beat of both songs.)

- It starts two seconds after a song, so skipping through songs loads nothing. It also waits until the music itself is loaded well ahead, and stops as soon as the music needs the connection. A song whose file has already arrived is finished all the same.
- Until the waveform is there, the part you have not heard is a thin line, or on *Queue* a plain block. It stays that way for songs longer than 20 minutes, and if TIDAL refuses the request.
- Downloaded songs are read from disk. Offline, only those have a waveform ahead of the music. The same goes for *Data saver* as the streaming quality, unless *Lyrics from LRCLIB, word by word* is on, because the words need the waveform.
- Each song is drawn by its own loudness, so a quiet song uses the height as well as a loud one.
- Oxytide keeps the waveforms of up to 200 songs until you quit.

*Settings → Appearance → Waveform of the whole song* switches the loading off, unless *Lyrics from LRCLIB, word by word* is on or songs are mixed. The waveform then builds up while the song plays.

#### Lyrics word by word

TIDAL gives a time for each line only. On *Lyrics* the whole sung line starts just right of the playhead, and elsewhere it lights up as a whole. *Settings → Appearance → Lyrics → Lyrics from LRCLIB, word by word*, off at first, asks [LRCLIB](https://lrclib.net) for a time for each word. The words then run through the playhead of a `timeline`. In both styles of `lyrics` and in the *Full lyrics* drawer they light up from left to right as they are sung:

- Oxytide sends the title, artist, album and length of a song to lrclib.net. It only asks about a song that has played, and only while something that shows lyrics is open: a view with a `timeline`, a column or a single line of lyrics, or the *Full lyrics* drawer. A program that asks the [local API](#apilyrics) for lyrics counts as well, and so does an overlay that [shows lyrics](#lyrics). The next song is not asked about before it plays.
- Word times are shown only if they fit the sound of the song, which Oxytide checks while it loads the waveform. For that it loads the current and the next song a second time, about 3 MB each, while lyrics are open. It does so in designs without a `timeline` too, and with *Waveform of the whole song* off. Songs over 20 minutes are not checked. Songs that do not pass keep TIDAL's lines. Some songs with good word times do not pass, and now and then one with wrong times does.
- At an ordinary change to the next song the words are there from the start. After a jump to another song TIDAL's lines show first, and the words take their place once the waveform is loaded.
- With the setting on a waveform takes a few seconds longer to load. If you switch it on while a song's waveform is already there, that song is loaded once more.
- W, or *Hide LRCLIB lyrics for this song* in the song's menu, brings back TIDAL's lines for one song. Oxytide remembers that.
- Where TIDAL has no lyrics, LRCLIB's lines or text are shown, in every design.
- Nothing from LRCLIB is written to disk. Oxytide asks again after a restart.

What depends on your computer:

- Without OpenGL 3.3 or OpenGL ES 3.0, Flood looks like Glass, in this view too.
- On a graphics card that is too slow for it, the relief gets half as many blocks in each direction, and then also loses its smooth edges. Oxytide tries the finer one again when you open the view some minutes later. Closing the window to the tray does not reset this.
- Frames count as late only while the view is moving in a focused window, and a gap of more than a second is not counted. A hidden or unfocused window never makes the relief coarser. With paused music or *Calm* the view is mostly at rest, and then nothing is counted.
- A software renderer, which draws without a graphics card, gets the coarsest relief from the start and keeps it.
- In the focused window, Oxytide draws what moves as often as your screen refreshes. *Calm* and a window without focus draw at most 60 frames a second.
- A display that shows fewer than about 45 frames a second can end with the coarsest relief too, because Oxytide takes its frames for late ones.
- If drawing the relief fails, it steps down in the same way, and in the end the flat cover stands there.
- If Oxytide cannot make the picture that the opening needs, the view fades in and closes at once.

It does not:

- load the waveforms of songs further back in the queue than the next one. On *Queue* they are plain blocks, unless you have heard or downloaded them.
- change the order of the songs on *Queue*.
- remove a song on *Queue* from the keyboard. Tab, Enter and Space play the songs in view and press *Clear*.
- play animated covers.

### What a design leaves out

A design does not need a place for everything. The functions that it leaves out, or that have no room in the present window, can still be reached:

| Not in the drawing | Where it is |
|--------------------|-------------|
| `search` | At the top of the search page. Ctrl + F and the settings menu lead there. |
| `nav` | Home and *Playlists* are in the settings menu, also if `show` leaves out `"home"` or `"playlists"`. *Playlists* opens the wall of covers over the page. *Mixes* is below it if another drawing of `[main]` has `"mixes"` in a `show`. A design without that word has no such entry, and Home lists the mixes in every design. *Artists* is in the menu wherever *Playlists* is, and also if the `nav` in view is a list of words without `"artists"`. The library with its covers lists the artists itself. |
| `settings` | In `nav`. If the main view has room for neither, in the "…" menu. A detail view without `settings` has a *Settings* entry in its "…" menu, and the menu that it opens also leads to Home, *Playlists*, *Artists* and, where the design offers it, *Mixes* unless the view has a `home`, and to *Search* unless it has a `search`. |
| `queue` | If the detail view has a `timeline` and a `relief` with room for the covers of *Queue* in that window, the queue button opens it on *Queue*. The covers need about 22 points of the relief's own area around the height where they stand, and a timeline at least 180 wide and 16 high. Otherwise, without a song, or pressed from the keyboard, it opens a drawer. The jam does not open on *Queue*. If only one of the two views has a `queue` with room, the queue and the jam open there while that view is open, and in the drawer while the other one is. A theme without `[detail]` has the one from Glass, which has no `queue`. |
| `tabs` | Lyrics and credits are in the "…" menu and open in a drawer. The lyrics are called *Full lyrics* where the view has `levels`. The main view has these entries too if the detail view has no `tabs` at that window width, unless it has `levels` there and `tabs` at another width. |
| `levels`, if it has no room | The mouse wheel over the `timeline` |
| `close` | A tile in the top right corner |
| `seek` | A `timeline` seeks too. The left and right arrow keys move 10 seconds. Dragging works in areas with `drag = "seek"`. |
| A button of `controls` | In the "…" menu. `"detail"` is there only if nothing else opens the detail view, or if it is in `buttons` and has no room in a row with that menu. |
| Anything that opens the detail view | *Full-screen player* in the "…" menu, or the key F |
| The song with its menu | *Song* in the "…" menu |

The "…" button is part of `controls`. If it has no room there, its entries are in the settings menu, or under a "…" tile in the top right corner if the view has no `settings`.

Two keys work in every theme: Ctrl + , opens the settings, and F opens or closes the detail view while a song is loaded. Esc closes one thing per press: first a menu or dialog, then the drawer, then the detail view, then the wall of playlists, mixes or artists.

### Problems and limits

A file with a mistake is listed below the theme picker with the line and the reason, for example `line 24: "titel" is not an element, did you mean "title"?`. Smaller mistakes are only warnings, and the file is used.

**Refused:**

- Mistakes in the TOML, wrong values, and names that are neither an element nor a group
- Sections and lists that are nested more than 16 levels deep
- A `format` other than `2`, or no `name`. A higher number gives a message such as `"format = 3" needs a newer version of Oxytide`.
- A word that is twice in `buttons` or in a `show`
- An element in a view that it is not for, or a second `content`, `relief`, `timeline` or `levels`
- A `timeline` in a drawing without `levels`
- A group four deep, a ninth narrow drawing, or two narrow drawings with the same `below`
- `size = "fit"` in an `auto` column or row, or a third pair of font and size above 100 points
- A `[main]` without `content`, without `controls` that have `play`, or without a way to the settings, which is `settings` or a `nav` that shows `"settings"`. This goes for each narrow drawing as well.
- One of these in a column or row of size 0, or `content` or the play button in one that is too small for it in every window. This goes for the rows of `rows_scrolled` as well.
- `rows_scrolled` without `rows`, with another number of entries, or with a changed row that has `fr`, `auto` or `%` in one of the lists
- More than 32 columns or rows in a drawing, more than 64 elements or 64 groups in a drawing with its groups, or a size above 100,000 points, 100,000 `fr`, or 10,000 `vw`, `vh` or `%`
- `background = "flood"` in `[detail]`, or without `recipe = "duo"`

**Only a warning:**

- Keys that Oxytide does not know, so a theme for a newer version can work in an older one
- Keys that do nothing where they are, such as `radius` without a `background`, or `rows_scrolled` anywhere but in a group of `[main]`
- Sections that no drawing uses
- A design without `format = 2` at the top. Oxytide reads it as a colour theme and uses only its colours. If it has none that can be used, it is refused.
- A group without `rows` in an `auto` row, or without `columns` in an `auto` column
- Fonts that cannot be used, or only without some of their letters

**Files:** a design can be 64 KB large, and a colour theme 16 KB. Only regular files count, and links to them. The name has to end in `.toml`, in small letters. Files such as `mine.toml.txt` or `mine.TOML` are listed with the name that they need. The picker lists the first 100 by name.

With home-manager, a theme file can be a link into the Nix store, but a font has to be copied:

```nix
xdg.configFile."oxytide/themes/mine.toml".source = ./mine.toml;

home.activation.oxytideFonts = lib.hm.dag.entryAfter [ "writeBoundary" ] ''
  run install -Dm644 ${./Inter-Regular.ttf} "${config.xdg.configHome}/oxytide/themes/Inter-Regular.ttf"
'';
```

### Before you share a design

A design that looks right in your window can be too tight in another. Try these:

- The smallest window. Make the window as small as it goes, which is 960 × 600, and press Ctrl + Plus until nothing grows any more. That is an interface size of 200 %, although the settings page only shows up to 150 %. Your design now has 480 × 300 points. Ctrl + 0 goes back to 100 %.
- A song with a long title.
- The queue open.
- The detail view, in a large window and in the smallest one.
- *Settings → Appearance*. There should be no warnings below the theme picker.

If the design names font files, send them along with the `.toml` file. They go into the same themes folder.

---

## Colour themes

A file without `format` changes the colours of Glass and nothing else.

### Format

```toml
name = "Midnight"                 # required, shown in the picker
author = "you"                    # optional
description = "Cool blue on navy" # optional, shown as a tooltip
follow_cover = false              # optional, see below

[colors]
accent = "#8ab4f8"                # required: buttons, highlights, active things
panel = "#0f1220"                 # optional: the tint of the glass panels
wallpaper = ["#1a2a6c", "#2b1a5e", "#0b3a5c"]   # optional: 1 to 3 colours of the background
light = 0.0                       # optional: 0 dark ... 1 bright backdrop
```

| Key | Meaning | If left out |
|-----|---------|-------------|
| `name` | Name in the picker (max. 40 characters). | The theme is refused. |
| `follow_cover` | `true`: the colours follow the cover of the playing song like Glass does; the colours below are used when there is nothing to follow (nothing playing, grey cover). `false`: always these colours, and no blurred cover behind the app. | `false` |
| `colors.accent` | The accent colour. | The theme is refused. |
| `colors.panel` | Tint of the glass panels. | A very dark version of the accent's hue. |
| `colors.wallpaper` | The colours of the soft background (and of the "Liked Songs" tile). With one colour all three spots use it, with two the second is used twice. | Derived from the accent. |
| `colors.light` | How bright the backdrop is. Bright backdrops get more opaque panels so text stays readable. | Worked out from the wallpaper colours. |

Colours are written `#rrggbb` or `#rgb`.

### What is corrected for you

The text in Glass is light on dark panels, so a colour theme cannot make the panels light. A whole design can. To keep everything readable:

- the **panel** colour is darkened if it is lighter than 20 % lightness;
- the **accent** is lightened until it has a contrast of at least 4.5 against the glass (an accent is also used as text and as button fill).

A file that cannot be used (a typo in a colour, a missing `accent`, …) is listed under the theme picker with the line and the reason.

### Tips

- Start from [`examples/themes/midnight.toml`](examples/themes/midnight.toml) or `sunset.toml`.
- `follow_cover = true` with your own `accent` and `wallpaper` gives you a dynamic theme with a nice fallback.
- Share a theme by sending the file. There is nothing to install except putting it in the folder.

---

## Overlay themes

The look of the [overlay page](#overlay-api) is one CSS file. Six themes come with Oxytide, and you can write your own if you know a little CSS.

| Theme | Look |
| --- | --- |
| Waveform | A card with cover, title, artist and the waveform of the song, its played part bright. The blurred cover turns slowly behind them. The default. |
| Fill | A large title that fills with the light colour as the song goes on. |
| Handover | The lower bar has the colours of the next song and grows towards its cover. |
| Outline | No card: cover and outlined text, the progress rises beside the cover. |
| Sleeve | A large cover, the progress runs around it as a frame. |
| Classic | The card Oxytide had before, with its own colours and font. It grows when there is a next song. |

### Your own theme

1. In *Settings → Overlay & API*, switch on *Overlay web page* and pick the theme under *Look* that is closest to what you want.
2. Press *Copy this theme*. Oxytide writes a copy such as `fill-copy.css`, picks it and opens the folder.
3. Open the file in a text editor, change something and save. The overlay shows it within about two seconds, even while Oxytide's window is hidden.

The folder:

| System | Folder |
| --- | --- |
| Linux | `~/.config/oxytide/themes/overlay/` |
| Windows | `%APPDATA%\oxytide\themes\overlay\` |
| macOS | `~/Library/Application Support/oxytide/themes/overlay/` |

A file name may only have small letters, digits, `-` and `_`, at most 40 of them, and ends in `.css`.

`?theme=<name>` in the address picks a theme for one browser source, so two sources can look different. The name is `waveform`, `fill`, `handover`, `outline`, `sleeve`, `classic` or the name of your file without `.css`. A file of yours that is called like a built-in theme, such as `fill.css`, is the one `?theme=fill` shows. With a name that no theme and no file has, the source shows the theme chosen in the settings. `?scale`, `?hide` and `?bar=0` work with every theme. `?bar=0` hides the part `progress` and changes nothing in a theme that shows the progress in another way.

"Custom CSS" of OBS goes on top of the theme. Rules written for the card Oxytide had before (`#card`, `#title`) no longer match anything, so use the classes below. A web font from outside does not load there either.

### Parts

| Class | What it is |
| --- | --- |
| `card` | Holds all the others but those of the lyrics. It sits in the bottom left corner and is invisible until `body` has `shown`. |
| `cover` | The cover, as an `img` inside. |
| `title` | The title, in a `span` inside. |
| `artist` | All artists of the song. |
| `progress` | Empty. Give it a look that shows how far the song has come. |
| `time` | Holds `position` and `duration`. |
| `position` | The time that has passed, such as `1:21`. |
| `duration` | The length of the song. The base style puts ` / ` before it. |
| `quality` | Bit depth and sample rate, such as `24-bit / 96 kHz`. |
| `next` | The next song. Holds a `b` with the word "Next" and the three parts below. |
| `next-title` | Its title. |
| `next-artist` | Its artists. |
| `next-cover` | Its cover. This one is the `img` itself. |
| `lyrics` | Holds `line` and `next-line`. It is not in the card: it stands above it, or below it if the card is at the top, and is as wide. It is invisible until `body` has `shown` and `has-lyrics`. |
| `line` | The line of the [lyrics](#lyrics) that is being sung. Each word is a `span`. When the line changes, the old one leaves as a second `line` for up to 0.4 seconds. |
| `sung` | A word of `line` that has begun. It [fills](#lyrics) for as long as it is sung. |
| `next-line` | The line after it. |

Before your theme, the page loads a base style. It places the card and the lyrics, fades them in and out, lets a picture fill its box, and cuts a title or artist that does not fit with "…". The two names of the next song stand in one line of text, where the base style cannot cut them: give `next` `display: flex`, or cut `next` as a whole. Your theme can change all of the base style.

### States

`body` has these classes while they apply.

| Class | Meaning |
| --- | --- |
| `shown` | Music plays and the card is meant to be seen. It goes when the music pauses, when Oxytide stops answering, and after `?hide`. |
| `has-wave` | The waveform is there. |
| `no-next` | No song follows. The base style keeps the space of `next` and hides what is in it. |
| `no-quality` | Bit depth and sample rate are unknown. |
| `has-lyrics` | A line of the lyrics is shown, the one being sung or the next one. |
| `only-lyrics` | The address has `?show=lyrics`. The card is not displayed. |
| `card-at-top` | The card is nearer to the top of the page than to the bottom. The base style then puts the lyrics below it. |

### Variables

| Variable | Meaning |
| --- | --- |
| `--progress` | How far the song has come, `0%` to `100%`. Set 4 times a second. |
| `--dark`, `--mid`, `--light` | Colours of the cover. A grey cover or none gives Flood's violet ones. |
| `--soft` | For lesser text, readable on `--dark` (contrast 4.5). |
| `--mute` | For the part of the song still to come, visible on `--dark` (contrast 3). |
| `--deep` | A ground a little lighter than `--dark` that `--light` can be read on. |
| `--next-dark`, `--next-mid`, `--next-light`, `--next-soft`, `--next-mute`, `--next-deep` | The same six for the next song. Without one, those of the current song. |
| `--wave` | The waveform as a picture, to be used as a `mask`. Only there with `has-wave`. |
| `--blur` | The cover as a small, strongly blurred picture for a background: `background: var(--blur, var(--dark)) 0 0 / 100% 100%`. It is dark enough for white text (contrast 6). Not there without a cover or while it is still loading. |
| `--played` | For how many seconds music has played since the page was opened, as a plain number. Set 4 times a second, and it stands still while the music is paused. |
| `--card-width`, `--card-height` | The size of the card, for a place next to it. Not there while the card is not displayed. |
| `--word-time` | Set on each word with `sung`: how long it is sung, such as `0.42s`. It is `0s` if the lyrics have no times for words. |

### Settings of a theme

A theme can set these on `.card`, and the four for the lyrics on `.lyrics`. With `?show=lyrics` the base style [sets its own](#lyrics) `--line-lines` and `--line-min`.

| Property | Meaning |
| --- | --- |
| `--wave-bars` | The waveform in so many bars, at most 240. Without it, no waveform is loaded. |
| `--wave-bar` | The width of a bar as a share of its place, `0.05` to `1`. `0.65` if you leave it out. |
| `--title-min` | A title that does not fit gets smaller, down to this size in pixels, before it is cut. |
| `--title-lines` | If it still does not fit, it may take this many lines. |
| `--line-lines` | A long line of the lyrics wraps to this many lines. The base style has `2`. |
| `--line-min` | If it still does not fit, it gets smaller, down to this size in pixels, before it is cut. The base style has `14`, and `20` with `?show=lyrics`. |
| `--sung`, `--to-sing` | The colours of the words that were sung and of those to come. The base style has `#fff` and `#b0b0b0`. |

A theme with `--wave-bars` loads the current and the next song once more for their waveforms, about 3 MB each. *Settings → Appearance → Waveform of the whole song* switches that off.

### An example

```css
/* Strip: cover, title and the waveform in a low card. */
.card {
  --wave-bars: 48;
  display: grid;
  grid-template: "cover title" 18px "cover artist" 15px "cover progress" 18px / 51px 1fr;
  column-gap: 8px;
  width: 300px;
  padding: 8px;
  border-radius: 8px;
  background: var(--dark);
}
.cover { grid-area: cover; }
.title { grid-area: title; font-size: 13px; font-weight: 700; }
.artist { grid-area: artist; color: var(--soft); }
.progress { grid-area: progress; align-self: end; height: 4px; background: linear-gradient(90deg, var(--light) var(--progress), var(--mute) var(--progress)); }
.has-wave .progress { height: 16px; -webkit-mask: var(--wave) 0 0 / 100% 100%; mask: var(--wave) 0 0 / 100% 100%; }
.time, .quality, .next { display: none; }
```

### Lyrics

With the switch *Lyrics* under *Settings → Overlay & API → Look*, the page shows the line being sung and, smaller, the next one. They stand above the card, or below it if the card is at the top. Songs whose lyrics have no times show none.

- Where the lyrics have times for words, each word fills while it is sung, from left to right, or from right to left in right-to-left text. A word that wraps, and the words of a line that mixes both directions, get brighter as a whole. So do all words if a theme turns the lyrics or stretches them unevenly. Without times for words, the whole line is lit from its start.
- When the line changes, the next one grows into its place and the old one leaves upwards. Without a next line to grow from, the new one fades in where it is.
- The next line shows from 5 seconds before it starts. In a break there is only that one, and nothing before then.
- A long line wraps to two lines, then gets smaller, and is cut off with "…" last. Next to its card, Sleeve has smaller text in up to four lines and no next line. With `?show=lyrics` it has the sizes and the next line of the other themes.
- The lyrics come and go with the card: in a pause, after `?hide` and when Oxytide closes.
- The shift of the lyrics that is set in Oxytide counts here too.
- For a page that shows lyrics, Oxytide loads them as it does for a program that reads [`/api/lyrics`](#apilyrics), also while its window is hidden. With [lyrics from LRCLIB](#lyrics-word-by-word) on, the songs you play are then sent to lrclib.net.

In the address of a source, whatever the switch says:

| Option | Meaning |
| --- | --- |
| `?lyrics=1`, `?lyrics=0` | With or without lyrics in this source. |
| `?show=lyrics` | Only the lyrics, without the card: larger, in the middle at the bottom of the source, and as wide as it allows. It wins over `?lyrics`. |

So one source can have the card (`?lyrics=0`) and another the lyrics.

A theme whose card is not 10 pixels from the left and from the bottom or the top has to move `.lyrics` itself, with both `top` and `bottom` if it moves them up or down.

With `?show=lyrics` the base style sets size, place and alignment itself. Change them there with `.only-lyrics .lyrics`, `.only-lyrics .line` and `.only-lyrics .next-line`. The box is 106 pixels high and cuts off what stands out, so give it more `height` for larger text or more lines. The `left` and the font family that you set on `.lyrics` carry over. The colours are set with `--sung` and `--to-sing` on `.lyrics` and with `color` on `.next-line`, with and without the card.

`.lyrics *, .lyrics ::after { animation: none !important; }` switches the motion off: words light up at their start, and lines change at once. An `animation` of your own on `.line .sung` takes the place of the filling, and `--word-time` tells it how long the word is sung. While a line changes, the page's motion goes before an `animation` on `.line` or `.next-line`.

The base style cuts off what stands out of `.lyrics` at the bottom, also a `box-shadow`, unless you set `clip-path: none` there.

This theme has its card at the bottom right:

```css
/* Corner: a narrow card at the bottom right, with the lyrics above it. */
.card {
  left: auto;
  right: 10px;
  width: 280px;
  padding: 10px;
  border-radius: 8px;
  background: var(--dark);
}
.title { font-size: 13px; font-weight: 700; }
.artist { color: var(--soft); }
.progress { height: 4px; margin-top: 6px; background: linear-gradient(90deg, var(--light) var(--progress), var(--mute) var(--progress)); }
.cover, .time, .quality, .next { display: none; }
.lyrics { left: auto; right: 10px; }
/* without a card, over the whole width again */
.only-lyrics .lyrics { left: 10px; }
```

### Good to know

- Give `cover` and `next-cover` a size, or hide them with `display: none`. Without one the picture is as wide as the card.
- Where a theme fills the letters with a background (`background-clip: text`), colour emoji turn into shapes of one colour.
- Keep everything inside the card. Some people crop their source to it. The lyrics are the exception: they stand above or below the card and are never wider than it, except with `?show=lyrics`.
- Slow movement can hang on `--played`, for example `transform: rotate(calc(var(--played) * 5deg))`. It costs less than an animation and also works in programs that switch animations off.
- A card that keeps its size from song to song is easier to place.

### Fonts and pictures

`"Onest"` (400, 600, 700) and `"Unbounded"` (700) are there. Your own fonts (`.ttf`, `.otf`, `.woff2`) and pictures (`.png`, `.jpg`, `.webp`) go into the same folder, and `url()` finds them by their name:

```css
@font-face { font-family: Mine; src: url("my-font.woff2"); }
.title { font-family: Mine; }
```

A name may not start with a dot, and there are no subfolders. A font or a picture may be up to 10 MB. It can be a link only if the link stays inside the folder. A theme file may be a link to anywhere, for setups with Nix or dotfiles. After you change a font or a picture, press *Reload*.

### What is not allowed

A theme cannot run code and cannot reach the network, so a file from someone else cannot report what you play. The browser blocks every other address. `url()` reaches the files of the folder, and `data:` for pictures. Fonts have to be files. An address outside of the folder in `url()` only costs that picture or font. In `@import` it would cost the whole theme, so Oxytide reports it as a fault. For a font from Google Fonts or a similar service, download the font file, put it into the folder and use `@font-face` as above.

You can `@import` a file of the folder. A change in that file goes unnoticed until you press *Reload*, so a theme in one file is easier to work on. An imported file that is missing or broken counts as empty. If it has only just been saved, the overlay keeps its look for a few more seconds and then shows the whole theme.

### When a file is wrong

Oxytide checks for two mistakes that cost more than the line they are in: a brace, a bracket, a comment or a string that is never closed, which breaks everything after it, and an `@import` of another address, with which a browser drops the whole theme. *Settings → Overlay & API* then names the line, for example `my-card.css: line 12: this "{" is never closed` or `my-card.css: line 3: a theme cannot @import from another address`, and the overlay keeps the last version that worked.

The same happens when a file is gone, is larger than 256 KB or is no text. The last good version stays until Oxytide is closed, so a recording does not change its look in the middle. If there was no good version since the start, the overlay shows Waveform.

A browser skips any other mistake, such as a misspelt property, without a word. To find one, open the address of the overlay in a browser while music plays and use its developer tools.

The settings list the first 100 theme files.

---

## Overlay API

*Settings → Overlay* starts a small web server on `127.0.0.1` (port `7788` unless you pick another one; "all interfaces" makes it reachable from other devices on your network). It has two parts that are switched on separately:

| Path | Part | What it answers |
| --- | --- | --- |
| `/` (also `/index.html`) | overlay page | A transparent page with the song that plays, for a browser source in OBS and similar programs. Its look is a [theme](#overlay-themes). |
| `/overlay.json` | overlay page | What the page reads: the data of `/api/now`, the colours of the covers, the theme to show and, on request, the waveform (`track.wave`) and the address of the lyrics (`lyrics`). It may change at any time, so use `/api/now` for your own programs. |
| `/page/lyrics/…` | overlay page | The lyrics for the page, in the form of `/api/lyrics`, at the address that `/overlay.json` names. |
| `/page/…`, `/theme/…` | overlay page | What the page loads: its script, base style, fonts and covers, and the themes with their files. |
| `/api/now` | API | What plays now and next, as JSON (below). |
| `/api/lyrics` | API | The lyrics of the current song, with the times of lines and words, as JSON ([below](#apilyrics)). |
| `/api/cover` | API | The cover of the current song (`image/jpeg` or `image/png`), `404` when there is none. |

Only `GET` and `HEAD` are answered (anything else: `405`). A part that is switched off answers `404` with `{"error":"switched off in Oxytide's settings"}`; an unknown path answers `404`.

### Who may ask

- **Host:** the server answers only when the `Host` header is `localhost` or an IP address (with or without the port), so a web page cannot reach it under a domain name of its own (DNS rebinding). Anything else gets `421`. From other devices, use the computer's IP address.
- **Web pages:** a request without an `Origin` (OBS browser sources, `curl`, scripts) is answered, and so is the overlay page itself, with the matching `Access-Control-Allow-Origin`. A page from any other website gets `403`. So does a page that you open as a local file, because its `Origin: null` can come from any website as well. To let them in, switch on *Allow any website to read the API* in the settings (off by default). Without that switch, other websites cannot embed anything under `/page/…`, `/theme/…` or `/overlay.json` either, for example a cover as an `<img>`.

### `/api/now`

Nothing playing (or nothing loaded):

```json
{ "active": false, "playing": false, "track": null, "next": null }
```

A song is loaded:

```json
{
  "active": true,
  "playing": true,
  "position": 42.7,
  "duration": 215.0,
  "progress": 0.1986,
  "track": {
    "id": 123456789,
    "title": "Song",
    "artist": "Artist One, Artist Two",
    "artists": ["Artist One", "Artist Two"],
    "album": "Album",
    "duration": 215.0,
    "cover": "https://resources.tidal.com/images/…/640x640.jpg",
    "url": "https://tidal.com/browse/track/123456789",
    "liked": true
  },
  "next": { "id": 987654321, "title": "…", "artist": "…", "artists": ["…"], "album": "…", "duration": 180.0, "cover": "…", "url": "…", "liked": false },
  "quality": { "bits": 24, "rate": 96000 }
}
```

- `position` and `duration` are seconds; `position` keeps counting between updates while `playing` is true. `progress` is `position / duration` (0 when the length is unknown).
- `liked` says whether the song is among your liked songs. It follows within a second when a heart is changed, in the app or on another device once Oxytide has noticed. Until Oxytide has a list of your likes, from TIDAL or from its cache, it says `false` for every song.
- `next` is `null` when nothing follows.
- `quality` belongs to the song in `track`: `bits` is its bit depth and `rate` its sample rate in Hz. A value Oxytide doesn't know is `null`, and both are while the song is still loading.
- New fields may be added; existing ones keep their meaning.

### `/api/lyrics`

```json
{
  "id": 123456789,
  "status": "ready",
  "source": "lrclib",
  "offset": 0.0,
  "text": "Hey you\n\nBye",
  "lines": [
    { "start": 1.0, "end": 3.0, "text": "Hey you", "words": [
      { "start": 1.0, "end": 1.5, "text": "Hey" },
      { "start": 1.5, "end": 2.0, "text": "you" }
    ] },
    { "start": 3.0, "end": 5.0, "text": "", "words": [] },
    { "start": 5.0, "end": 215.0, "text": "Bye", "words": [] }
  ]
}
```

- `id` is the song, as in `/api/now`, or `null` when no song is loaded.
- `status` is `loading`, `ready` or `none` (no lyrics, or no song).
- `source` is `tidal` or `lrclib`, and `null` unless `status` is `ready`.
- `start` and `end` are seconds. To find the line being sung, add `offset` to the `position` of `/api/now`. It is the shift of the lyrics that is set in Oxytide.
- A line without `text` is a break. `words` is empty when there are no times for the words of a line. `lines` is empty when the lyrics have no times at all, and then there is only `text`.
- For ten seconds after a request, Oxytide loads lyrics as if you had them open, even if its window is closed. The first answer is therefore often `loading`. Ask again every few seconds: this keeps the lyrics coming for the next song, and the times of the words can arrive later than the lines. A request that a browser sends for another website loads nothing, unless *Allow any website to read the API* is on.
- [Lyrics from LRCLIB](#lyrics-word-by-word) are only used if they are switched on in Oxytide. While a program asks for lyrics, the songs you play are then sent to lrclib.net.

---

## Versions

A whole design names its version with `format = 2`, and a colour theme has none. Oxytide ignores keys that it does not know, in a whole design with a warning. The overlay API only ever gains fields.
