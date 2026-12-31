# The overlay: a new look, and one CSS file per theme

The overlay page (Settings → Overlay & API) is a plain dark card that has not changed since
it was added. It asks for a font many computers lack, takes no colour from the cover, and
nobody can change it without building Oxytide. It gets a new look with the waveform of the
song, and its look becomes a file.

## What matters

Someone who watches a recording or a stream sees at a glance which song is playing, which
one comes next and how far the song has come. Sample rate and bit depth are a small extra.

- The page has to work without knowing what is behind it: no blur of the game, readable on
  dark, bright and busy pictures.
- It has to work at 5 pictures a second with CSS transitions switched off, because some
  recorders fetch it that way. Nothing may be said by motion alone.
- It fits into 400 × 300 points and keeps its size when the song changes, because recorders
  crop it and a card that grows would jump. Only Classic is left as it is.
- An overlay theme can neither run code nor reach the network.

Not part of this: lyrics in the overlay, an editor in the app, scripts in themes, and
overlays that follow the app's own theme.

## Approaches

1. **One CSS file per theme over a fixed page (chosen).** The overlay is a web page, so CSS
   can already do everything a look needs. A trial built five very different designs over the
   same page with 10 to 15 lines each. The price: a browser skips what it does not
   understand and names no line.
2. A TOML file like the app's themes. Mistakes are reported with their line, but each effect
   (a title that fills up, a ring around the cover) would need a key of its own first.
3. A section `[overlay]` in the app's theme. Overlay and app could not be chosen apart, with
   the limits of 2.

## The new look: "Waveform"

A card of 320 points with round corners, 10 points from the bottom left corner, about 100
points high. Behind the text lies the blurred cover, which turns slowly while music plays:

```
┌──────┐  Title
│cover │  Artist
│      │  ▁▂▂▅▇▇▅▃▂▅▇▇▆▃▂▁   waveform, played part bright
└──────┘
1:21/3:34 Next  Title · Artist        24-bit / 96 kHz
```

- Font: Onest, which ships with Oxytide and is served with the page.
- Colours: white on the blurred cover, which is made darker or lighter until white has a
  contrast of 6 on its brightest place. Without a cover, a dark gradient of Flood's own
  colours. The other themes take `dark`, `mid` and `light` of the cover, by the same recipe
  as in Flood.
- The movement hangs on the time that music has played, not on a CSS animation. A recorder
  that switches animations off shows it too, and it costs only the 4 pictures a second that
  the progress needs anyway.
- The waveform is the progress. Until it is there, and where it cannot be had, a plain bar
  takes its place in the same row.
- What does not fit ends with "…". A missing next song or missing audio values leave their
  place empty, and the card keeps its size.
- The card shows while music plays and fades out when it pauses, as today.

## Themes

Six come with Oxytide. The page and the parts are the same for all.

| Theme | Look |
| --- | --- |
| Waveform | The one above. The default. |
| Fill | A large title in Unbounded that fills with the light colour as the song goes on. |
| Handover | The lower bar has the colours and the cover of the next song and grows towards that cover. |
| Outline | No card: cover and outlined text, the progress rises beside the cover. |
| Sleeve | A large cover, the progress runs around it as a frame. |
| Classic | The card as it was until now, with its own colours and font. It still grows when a next song appears. |

Own themes are files in `themes/overlay/` next to the app's themes, for example
`~/.config/oxytide/themes/overlay/my-card.css`. File names follow the rule of the app's
themes: small letters, digits, `-` and `_`.

Settings → Overlay & API gets the section **Look**:

- a picker with the six themes and the own files,
- **Copy this theme**, which writes the theme in use into the folder, picks the copy and
  opens the folder,
- **Open folder** and **Reload**.

A saved change shows in the overlay within about two seconds, also while Oxytide's window is
hidden. `?theme=<name>` in the address picks a theme for one browser source, so two sources
can look different. `?scale` and `?hide` keep working with every theme. `?bar=0` hides the
part `progress`, and changes nothing in a theme that shows the progress in another way.

### What a theme can use

The parts, as classes: `card`, and in it `cover` (with an `img`), `title` (with a `span`),
`artist`, `progress`, `time` (with `position` and `duration`), `quality` and `next` (with `b`
for the word, `next-title`, `next-artist` and `next-cover`). A theme arranges, styles or hides them.

`body` says what there is: `shown`, `has-wave`, `no-next`, `no-quality`.

| Variable | Meaning |
| --- | --- |
| `--progress` | How far the song has come, `0%` to `100%`. Set 4 times a second. |
| `--dark`, `--mid`, `--light` | The colours of the cover. |
| `--soft` | For lesser text, readable on `--dark` (contrast 4.5). |
| `--mute` | For the part of the song still to come, visible on `--dark` (contrast 3). |
| `--deep` | A ground a little lighter than `--dark` that `--light` can be read on. |
| `--next-…` | The same six for the next song. Without one, those of the current song. |
| `--wave` | The waveform as a picture, to be used as a `mask`. |
| `--blur` | The cover as a small blurred picture for a ground, dark enough for white text (contrast 6). |
| `--played` | For how many seconds music has played on the page, as a number. It stands still in a pause. |

A theme can set these on `card`:

| Property | Meaning |
| --- | --- |
| `--wave-bars` | The waveform in so many bars, up to 240. Without it, none is loaded. |
| `--wave-bar` | The width of a bar as a share of its place, usually `0.65`. |
| `--title-min` | The title shrinks down to this size in points before it is cut off. |
| `--title-lines` | Then it may take so many lines. |

`"Onest"` (400, 600, 700) and `"Unbounded"` (700) are there. Fonts (`.ttf`, `.otf`, `.woff2`)
and pictures (`.png`, `.jpg`, `.webp`) in the overlay folder can be used by their name:
`url("my-font.woff2")`.

API.md gets a chapter with these tables and a small example.

### When a file is wrong

- A brace, a comment or a string that is never closed breaks everything after it. Oxytide
  looks for that, names the line in the settings and keeps the last good version in the
  overlay.
- An `@import` of another address costs the whole theme as well, because a browser then drops
  the stylesheet. It is named with its line in the same way. Oxytide checks nothing else in
  the CSS.
- The same goes for a file that disappears, is too large (over 256 KB) or is no text: the
  settings say why, and the last good version stays until Oxytide is closed. A recording must
  not change its look in the middle.
- Without a good version since the start, the overlay shows Waveform.
- A file that a theme brings in with `@import` is empty if it is missing or broken, and never
  the text of another theme. While nothing is known of it yet, the answer is `404`: the
  browser drops the theme, and the page keeps its look and asks again 5 seconds later.

## How it works

**The page** gets a stylesheet of its own with the basics, then the theme, then the script.
The script asks for `/overlay.json` once a second, as today, fills in the parts and sets the
variables. When the answer names another version of the theme, it loads the theme again. The
version is a part of the path, `/theme/<version>/<id>.css`, so the pictures and fonts of the
theme get new addresses with it. The theme is `null` while Oxytide does not know which one to
show, for example right after a start. The page then keeps the one it has. If it has none, it
loads the built-in one after five such answers.

**The server** (`src/overlay.rs`) answers new paths, all of them part of the overlay page and
switched with it: the script and the base style, the fonts, the theme and the files of its
folder, and the covers of the current and the next song. The rules for `Host` and `Origin`
stay. It serves a file of the folder only by its plain name and with one of the endings
above, up to 10 MB. Links are treated as the app does it: a theme file may be a link to
somewhere else, which setups with Nix or dotfiles need, a font or a picture may not.

The app looks at its own theme file only while its window is visible, and only at one. The
overlay therefore looks at its files itself, when a page asks, about once a second. A new
version counts once it was the same at two looks, and a new file at once if nobody has written
to it for 2 seconds. **Reload** reads all files that pages have asked for and changes the
version only then, because a page asks for an imported file once for each version.

**No code, no network:** the page is sent with a Content Security Policy. Scripts and fonts
come only from Oxytide. Styles come from Oxytide or stand in the page itself, because OBS
adds its "Custom CSS" that way. Pictures come from Oxytide or are `data:` pictures, which the
waveform is. No other address can be reached, so the covers come from Oxytide too, not from
TIDAL as now. Oxytide takes a cover from its disk if it is there. If one cannot be fetched, it
tries again after 10 seconds, since the page has no other source for it, and doubles the wait
after each failure up to 10 minutes.

**Other websites** cannot embed the files of the page, its covers or `/overlay.json`
(`Cross-Origin-Resource-Policy: same-origin`), unless "Allow any website to read the API" is
on. Otherwise one could try the covers of songs to find out which of them plays. `/api/…` stays
as it was.

**The answer** of `/overlay.json` and `/api/now` gains `quality` (`bits` and `rate` in Hz, each
`null` if unknown). Only `/overlay.json` gets the colours of both songs and the version of the
theme. They belong to the page, and the API makes no promise about them.

**The colours** are worked out where the cover arrives, in the thread that fetches it. The
cover of the next song is fetched only while an overlay page is asking.

**The waveform** comes from what the app already loads for the timeline: 240 values for the
whole song, scaled like there. A page whose theme uses it asks for them together with
`/overlay.json`. For ten seconds after such a request, Oxytide loads the waveforms of the
current and the next song as if the timeline were open, also with the window hidden. That is
how it already works for lyrics. Playback keeps its precedence on a slow connection. With
the switch "Waveform of the whole song" off, the overlay causes no loading. With Data saver
it only causes that of downloaded songs, which come from the disk, also where the timeline
would load more to check lyrics. A waveform that is there for another reason is shown in any
case. It costs about 3 MB for each song, which the help text of the switch and of the
overlay say.

## Tests

- Server: every new path, switched off, foreign `Host` and `Origin`, names with `..`, `/` and
  other endings, linked themes, fonts and pictures, files that are too large, the policy
  headers, a cover that arrives only at the second attempt, one that never arrives, and one
  that is on the disk. No test asks an outside server for a cover.
- Themes: found, copied, broken and repaired, gone; the last good version stays; broken or
  missing at the start; two pages with different themes; a change with the window hidden; the line of
  an open brace, comment or string, also with braces inside strings and comments, and of an
  `@import` of another address; an imported file that has just been saved, is missing or is
  broken.
- The six themes pass that check, use only parts and variables that exist, and name no
  address outside.
- Colours: `--soft`, `--mute` and `--deep` keep their contrast for the covers that Flood's
  tests use.
- Waveform: loaded only while asked for, also with the window hidden; not with the switch off;
  with Data saver only for downloaded songs, also with lyrics from LRCLIB on; the next song is
  there before it plays.
- By eye, in a headless Chromium: all six themes at 400 × 300, on dark, bright and busy
  grounds, with short and very long titles, letters the fonts lack, no next song, no
  waveform, no audio values, at the start and the end of a song, with transitions switched
  off, and with `?scale`, `?bar=0` and `?hide`. Then in a real recording.
- Load: what the page costs a browser compared with today, and Oxytide with an overlay
  asking compared with none.

## Decided without asking

- The new look is the default for everyone. Whoever wants the old card picks Classic.
- All five drafts are included, since each is a dozen lines and a good start for a copy.
- The page draws the progress 4 times a second instead of in every picture. On a card this
  size nobody can see the difference, and it costs a stream less.
