# The overlay: lyrics

The stream overlay can show the lyrics of the song that plays: the line being sung above the
card, and the next one smaller below it. They can also be a source of their own, without the
card. This builds on the [overlay themes](2026-12-31-overlay-themes-design.md).

## What matters

- Viewers can read along at a glance, on a dark, bright or busy picture.
- The card stays exactly as it is and does not move when a line comes or goes.
- It works with every theme, also with the ones people have already written.
- It works at 5 pictures a second with CSS transitions switched off.
- Whoever does not want lyrics notices nothing: no request, no loading, no other look.

Not part of this: lyrics without times, translations, an editor, and more than two lines of
the song at once.

## Approaches

1. **Above the card, as a part of the page (chosen).** The cards stay untouched, and a theme
   can move and style the text. The overlay gets higher.
2. A line inside the card. More compact, but every theme has to be rebuilt, long lines do not
   fit, and own themes would get nothing.
3. A lyrics theme. It would look most of a piece, but lyrics would exist in that theme only.
4. Text alone as a source of its own. It costs little once 1 is there, so it comes with it.

## What you see

```
We hung the lanterns over          the sung words white, the others dimmer
the water
And nobody asked who would row     the next line, small
┌──────┐  Paper Lanterns
│cover │  The Harbour Lights
```

- **Words light up one by one** where the lyrics have times for words. Otherwise the whole
  line is lit from its start. How they move is described under [Motion](#motion).
- **The text** is white with a dark edge and shadow, so it needs no box behind it.
- **A long line** wraps to two lines, then gets smaller, and is cut off with "…" last.
- **The next line** shows from 5 seconds before it starts. In a break there is only that one,
  and nothing before then. Its place stays free, so the line above it does not jump.
- **No lyrics, or none with times:** the place stays empty.
- **The lyrics come and go with the card**: in a pause, with `?hide`, and when Oxytide closes.
- The shift of the lyrics that is set in Oxytide counts here too.

The text is never wider than the card and grows upwards from it. Recorders that crop the page
and place it at the bottom then keep the card where it is. Sleeve is only 132 points wide: it
gets smaller text in up to four lines and no next line. Each theme with lyrics fits into
400 × 300 points.

## Switching it on

Settings → Overlay & API → Look gets the switch **Lyrics**, off at first: "The line being sung
above the card, for songs whose lyrics have times. With the lyrics from LRCLIB on, the songs
you play are sent to lrclib.net while an overlay is open."

In the address of a source:

| Option | Meaning |
| --- | --- |
| `?lyrics=1`, `?lyrics=0` | With or without lyrics, whatever the switch says. |
| `?show=lyrics` | Only the lyrics, whatever the switch and `?lyrics` say. |

With `?show=lyrics` the text stands in the middle at the bottom of the source, larger, and as
wide as the source allows. `?scale` and `?theme` work there too. The settings list this
address below the one of the overlay, with a button to copy it. So you can have the card in
one place (`?lyrics=0`) and the lyrics in another.

## Motion

- **Words:** a word fills from left to right for as long as it is sung, and from right to left
  in right-to-left text. A page that is opened in the middle of a word, or a jump into one,
  starts the filling where the song is. Words that wrap, and those of a line that mixes both
  writing directions, get brighter as a whole. Without times for words the whole line is lit
  from its start.
- **Lines:** the next line grows from its small place into the place of the line being sung.
  The old one moves up and fades fast enough that the two are never read on top of each other.
  The line after that fades in below. A line that did not stand there as the next one before,
  after a break or a jump, fades in where it is: in 0.2 seconds and readable from the start,
  while the old one goes in 0.1.
- The change takes 0.4 seconds at most and never delays a word.
- An animation that a theme sets on the words takes the place of the filling.
- Nothing runs on while the lyrics are hidden.
- Programs that switch transitions and animations off see the lyrics as they are without
  motion: words turn white at their start, and nothing of the old line stays behind.
- Nothing that moves is wider than the card.

## For themes

Next to `card`, `body` holds the part `lyrics`, and in it `line` and `next-line`. In `line`,
each word is a `span`, with the class `sung` once it was sung. `body` has the class
`has-lyrics` while a line is shown, and `only-lyrics` with `?show=lyrics`.

| | Meaning |
| --- | --- |
| `--card-width`, `--card-height` | The size of the card, for a place next to it. |
| `--line-min` | Set on `lyrics`: a long line shrinks down to this size in points. |
| `--line-lines` | Set on `lyrics`: it may take so many lines, usually `2`. |
| `--sung`, `--to-sing` | Set on `lyrics`: the colours of the words that were sung and of those to come. |
| `--word-time` | On each word with `sung`: how long it is sung. |

Without a word in the theme, the lyrics stand 10 points from the left and 8 points above a card
that is 10 points from the bottom. If the card is nearer to the top of the page, `body` has the
class `card-at-top`, and they stand 8 points below a card that is 10 points from the top. They
do not follow a card in any other place, as one at the right or higher up: such a theme has to
move `lyrics` itself, and API.md shows how.

## How it works

**The page** asks `/overlay.json` as before and adds `lyrics=1` or `lyrics=0` if its address
says so. If lyrics are wanted, the answer names their address, `/page/lyrics/<number>`. The number
follows from the content, so it changes with the song, with better lyrics for the same song,
and with the shift. The page fetches an address once, so the text does not travel every second.
The address is `null` while there is nothing to show. It works out the line itself from the place in the song and
draws again at the moment the next word or line starts, not only 4 times a second.

**The server** treats the new path like the others of the page: switched with the overlay, not
with the API, closed to other websites, and the same rules for `Host` and `Origin`. The answer
has the form of `/api/lyrics`, which itself stays as it is.

**Loading:** a page that wants lyrics counts as asking for them, exactly as a program that
reads `/api/lyrics`. For ten seconds Oxytide then loads the lyrics of the current and the next
song, also with its window hidden. If lyrics from LRCLIB are switched on, the songs that play
are sent to lrclib.net for it, as with lyrics that are open in the window. That source stays
off by default.

**If something fails:** an answer that is late or broken leaves the card alone. Lyrics of
another song are never shown: the page drops them with the song and ignores an answer for
any other than the current one. Text is put into the page as text, never as HTML.

## Tests

- Server: the address is there only when wanted, by the switch or the query; it changes with
  the song, the lyrics and the shift; the path is closed with the overlay off and to other
  websites and sandboxed frames, and open with the API off; `/api/lyrics` has not changed.
- Loading: nothing without the switch; the current and the next song with it, also with the
  window hidden; it ends ten seconds after the last request.
- Themes: the check of the built-in themes knows the new parts and variables.
- By eye, in a headless Chromium at 400 × 300: all six themes on dark, bright and busy grounds;
  with and without times for words; a very long line, one without spaces, right-to-left text
  and letters the fonts lack; a break, a pause, a jump back and a change of song;
  `?show=lyrics`; an own theme from before this change.
- The card is pixel for pixel the same with and without lyrics, and stays in place in the
  picture that a recorder crops.
- Load: the page with lyrics at 5 and at 60 pictures a second, compared with today.
