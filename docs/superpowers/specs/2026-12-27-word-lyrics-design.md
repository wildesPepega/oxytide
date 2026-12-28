# Word-by-word lyrics from LRCLIB

Design, 2026-12-27. It builds on `2026-12-23-design-themes-design.md`, sections
"Lyrics on the timeline", "The waveform of a whole song" and "Motion and CPU".

Since 2026-12-28 words are shown wherever lyrics are, see "Words in every design"
at the end. It replaces decisions 3 and 9 and what this text says about designs
without a timeline, about *Waveform of the whole song* and about the words of the
setting.

## What and why

TIDAL times whole lines. The timeline of the detail view can already show words
that are fixed to the time axis (`model::Lyrics::word_times`, `lyrics::Line::sung`,
`lyrics::place`), but only the demo mode fills them in. LRCLIB (lrclib.net) has
word times for about four in ten songs. This pull request asks LRCLIB, checks a
song's word times against the sound of the song and shows them where they pass.

The check is needed because most of LRCLIB's word times are wrong. Measured on
150 songs of the user (three samples of 50): 75 had word times, and of the 66
that could be judged 34 were good, 10 middling and 22 bad. Bad ones run 230 to
780 ms ahead of the singing, and no shift repairs them.

## Decided by the user

- LRCLIB is the only source of word times. It is off by default. The setting
  says plainly that title, artist, album and length of songs go to lrclib.net.
  The maintainer agreed.
- A song shows LRCLIB's word times if it passes the check, otherwise TIDAL's
  line times. Word times are never made up. LRCLIB may fill in where TIDAL has
  no lyrics.
- The check is rule 2 of the last test, unchanged (see "The check"). That test
  failed one of its marks: 1 of 21 accepted songs was wrong, its words 230 ms
  early. The user wants it built all the same, with two safeguards: the setting
  stays off by default, and LRCLIB's lyrics can be switched off for a single
  song, which then shows TIDAL's lines again. Oxytide remembers that.
- The user knows that after a jump to another song the words appear only once
  that song's waveform is loaded.

## What the user sees

With *Settings → Appearance → Lyrics → Lyrics from LRCLIB, word by word* on, in
a design with a timeline (Flood) and with *Waveform of the whole song* on:

- A song that LRCLIB times by word and that passes the check shows its words
  running through the waveform on the Lyrics level. In the last test that was
  21 of the user's 50 most played songs.
- At an ordinary change to the next song the words are there from the start,
  because the waveform of the next song is loaded ahead.
- After a jump to another song TIDAL's lines show first. When the waveform is
  loaded and LRCLIB has answered, the lines fade out and the words fade in.
- The song's menu has an entry that switches LRCLIB's lyrics off for this song,
  and the key W does the same. The song then shows TIDAL's lines, also after a
  restart, until the entry is used again.
- A song that has no lyrics at TIDAL shows LRCLIB's lines or text. This works
  in every design.

Everything else stays as it is: Glass, Board and designs without a timeline
show TIDAL's lines, and so does every song that fails the check.

## The check

A song's word times are accepted only if both hold:

1. **The gate.** The onset strength of the whole mix at the word starts, for
   301 shifts from -1.5 to +1.5 s in steps of 10 ms. The best value among the
   shifts from -50 to +50 ms (the window -53 to +57 ms) lies at least 2
   deviations above the median of all shifts.
2. **Short gaps.** At most 7 % of the gaps between neighbouring words of a line
   are shorter than 100 ms.

The numbers are not to be tuned. They were frozen before the last test.

**What the test showed** (task 0c, the user's 50 most played songs): 35 had word
times, 21 were accepted, of those 16 good, 4 middling, 1 bad. The rule threw
away 2 of 18 good songs and stopped 9 of 10 bad ones. Over all three samples 30
of 37 accepted and judged songs were good and one was bad.

**The onset strength** is the version made for the app (`fixed` in
`inapp.py`). It gave the same yes or no as the tested one for all 35 songs,
with gate values up to 0.44 apart. The tested one scales by a percentile over
the whole song and would need the spectrum of the whole song in memory.

- Input: what `audio::read_all` hands on, as mono (the mean of both channels),
  with the rate of its packets. Time 0 is the first sample it hands on. Since
  pull request #15 that is where the song begins, so word times, the waveform
  and every stream that plays share one time base.
- One spectrum every 10 ms: frame `i` is centred on sample `i · rate / 100`
  (rounded down), 1024 samples at 22050 Hz with a Hann window, zeros beyond the
  ends of the song. Kept are the magnitudes from 200 to 4000 Hz.
- Each frame is divided by a running mean of the band's mean magnitude
  (`run = level / 300 + run · 299 / 300`, plus 1e-6), multiplied by 5, and
  `ln(1 + x)` is taken.
- The flux of frame `i` is the sum over the band of what rose from frame
  `i - 1` to frame `i + 1`. The first and last frame have 0.
- The flux is normalised against its surroundings: mean and deviation over a
  Hann window of 301 frames, `(flux - mean) / (dev + 0.3 · median(dev))`,
  clipped to -1 … 4. This is the curve, one value per 10 ms.
- The gate reads the curve at every word start plus each shift, linearly
  between two values and 0 outside the song, takes the mean over the words,
  smooths the 301 means with (0.25, 0.5, 0.25) and compares as above. The
  deviation is that of the 301 smoothed means.

The stored waveform cannot stand in for the curve: with its values 19 of 35
answers changed.

**Other rates.** TIDAL's lowest quality decodes at 22050 Hz, and that is all
the test saw. A saved song is read from disk and can have 44100 Hz or more. The
frame then has the power of two nearest to `1024 · rate / 22050` samples (2048
at 44100 and 48000 Hz), which keeps the 46 ms and the 21.5 Hz per bin. A stream
whose rate changes on the way gets no curve.

## Decisions

Each with its reason, and what it costs if it is wrong.

**1. LRCLIB is asked only for a song whose check can run, or that has no
lyrics.** The app asks about the current song only once it has played in this
run, while a view that needs its lyrics is open, and either its curve is there,
or TIDAL has answered that it has no lyrics and the song began to play at least
two seconds ago. A request that failed is no such answer. The song then shows as
one without lyrics, only its curve lets it be asked about, and no lines of
LRCLIB stand in for TIDAL's without the check. A pause after that changes nothing. A song that is there
paused after the start is not asked about before its first play. Such a view is
one that calls `load_track_info` in the frame: a detail view with a timeline on
any level (the words have to be there when the user goes on to the Lyrics
level), a lyrics column, the single sung line and the Text drawer. Once it is
closed, nothing is sent, not even for the song it was open for. A song that
still waits for its request is taken back when the view closes or the setting
goes off. So a request needs a view with a timeline, a loaded waveform and the
setting, or a song without lyrics. Skipping through songs sends nothing,
because a waveform is only loaded after two seconds. The next song is not asked
about before it plays. Rejected: asking at every song
start, which would send every song the user hears; asking for the next song
ahead, which would send songs that may never play. Cost if wrong: one condition;
after a jump the words come a moment later than they could.

**2. The curve is computed by the waveform loader, in the same pass.** With the
setting on, the loader computes it for the current and the next song. A song
whose waveform is already there without a curve is loaded once more, at most
once per song and run. That happens when the setting is switched on in the
middle of a session. The curve is dropped as soon as the song has its verdict;
the app keeps at most 8. Rejected: computing it always, which would cost every
user processor time for a setting that is off. Cost if wrong: about 3 MB of
traffic for such a song.

A load whose file has arrived is not stopped when playback needs the
connection; one that still downloads gives way as before. With the curve a load
takes a few times longer. Where it was still computing when the next song is
fetched ahead, at second 5, it was stopped although its file was there, and the
words came about 4 s later.

**3. Without a curve there is no check and so no words.** That covers a closed
or hidden detail view, designs without a timeline, *Waveform of the whole song*
off, songs over 20 minutes, a failed load and no connection. These show TIDAL's
lines as today. A saved song is read from disk, so its check runs on that file.
The test never saw such a file; see "Other rates". Cost if wrong: saved songs
are judged less well, and one condition takes them out.

**4. In a jam nothing changes.** Lyrics are each listener's own. Nothing about
them goes to the room, and each app asks LRCLIB only if its own setting is on.

**5. Text and lines in word mode are LRCLIB's.** The times belong to that text.
The app shows one source per song everywhere: when the timeline shows LRCLIB's
words, the column and the single line show LRCLIB's lines. If LRCLIB holds
another version of the song, the check rejects it where the words miss the
sound. A version that fits the sound and differs in wording is shown, and the
switch for the song brings TIDAL's back. Rejected: comparing with TIDAL's
lines. In the first two samples every record passed that comparison, good or
bad, and it was not part of the tested rule. Cost if wrong: a song with other
words than TIDAL's, one click to undo.

**6. Filling in.** "No lyrics at TIDAL" means no lines and no text. Then
LRCLIB's record is shown as it is: lines with times if it has them, else its
text. Line times are not checked; there is no test for them. Its words show as
words only after the check, like everywhere else. Where TIDAL has text without
times, that text stays unless the words pass. Cost if wrong: one condition.

**7. The change from lines to words.** Two things keep it calm.
At a song change the app holds TIDAL's lines back for up to 1.5 s while
LRCLIB's answer is under way, or while a song whose curve is there has not
begun to play. So the usual song goes straight to its words and
the timeline keeps the zoom of the song before instead of going out and in.
When words are accepted later, the text on the timeline fades out in 0.18 s,
the lyrics are exchanged and the new text fades in over 0.25 s. The zoom glides
as it already does. The lyrics column keeps its place and glides to the sung
line. Rejected: a cross-fade, which needs two fonts in the texture at once;
changing at a line start, where the line before would still jump. Cost if
wrong: two numbers.

**8. The switch for a single song** is an entry in the song's menu, which
every accepted design can reach (the right click on a song, and the "…" menu
where a design has no place for it), and the key W. It is offered for the
current song while LRCLIB's lyrics are shown, and for any song that is switched
off, but only while the setting is on. The ids of the songs live in the
settings file, at most 5000, the oldest dropped first. Cost if wrong: an entry
in another place.

**9. Designs without a timeline** load no waveform, so they never ask about
words and show TIDAL's lines. Only filling in reaches them. Their look does not
change. Rejected: lighting up words in the column of Glass. That is a new look
for Glass and needs a waveform it does not load.

**10. A word's end.** LRCLIB gives a start per word and an end per line. The
end of a word is the start of the next word of its line. The last word ends
with its line, or with the start of the next line, or at its own start. The
end only decides how wide a word is drawn (0.85 to 1.3 of its natural width).
No start is derived from anything. A word that LRCLIB writes with a space
inside becomes two words with the same times; parts without a space between
them become one word that starts with the first part.

**11. `lyricsfile` is read by a small reader of our own.** There is no YAML
library in `Cargo.lock`, and a new dependency is not needed for the one shape
that two known writers give it (see "LRCLIB"). The reader knows block mappings,
block sequences, `[]` as the empty list and scalars (plain, single quoted,
double quoted with the escapes of both writers). A value may go on over lines
that are indented deeper than its map or list, folded as YAML says, because
LRCGET folds at 80 columns: without that, one long line would cost a song all
its words. Keys stay on one line. Block text (`|`, `>`) is skipped, which is
fine for `plain`, as that is not read from here; under any key that is read it
costs the record its word times. The reader
takes every text as the characters that stand there, so `No` and `1.0` stay
text. Anything else (other flow style, anchors, tags, a second document) makes
the record a record without word times. It never guesses. Cost if wrong: songs
whose file is written in another style get no words, visible in the log.

**12. No new dependency for the spectrum either.** `eq::fft` is a radix-2
transform in the tree, and all frame sizes are powers of two.

**13. Nothing from LRCLIB is written to disk.** LRCLIB grants no licence for
the lyrics. Answers live in memory until the app quits (at most 64 songs), a
"not found" for 6 hours. On disk are only the setting and the ids of songs that
are switched off. Cost: every run asks again, one or two small requests a song.

**14. The port is proved against the Python of the test.**
`scripts/word-lyrics-check.py` holds the functions of the test unchanged and
makes a made-up song from whole numbers and one stream of dice, which Rust can
make sample for sample. Its output is written into the plan before any Rust
exists, and the Rust test must reach those numbers. No task contacts LRCLIB or
TIDAL. The real check is the user's test version at the end.

## LRCLIB

Sources: https://lrclib.net/docs, https://lrclib.net/developers/terms,
https://lrclib.net/privacy, the server's code
(https://github.com/tranxuanthang/lrclib) and the format
(https://github.com/tranxuanthang/lyricsfile/blob/main/SPECIFICATION.md).

- Request: `GET https://lrclib.net/api/get` with `track_name`, `artist_name`
  (the main artist: with all artists joined one song lost its word times),
  `album_name` and `duration` in seconds. On 404 once more without the album,
  which found one more song of 50. The search endpoint is not used: its answers
  are large and its terms may be published as popular searches.
- The server matches title and artist after normalising them, the album if
  given, and the length within 2 s. Of several matches it returns the lowest
  id, with or without word times. A length outside 1 to 3600 gives 400.
- `User-Agent: Oxytide v<version> (https://github.com/wildesPepega/oxytide)`.
  Nothing about the user is sent. The server may log address, User-Agent, URL
  and time.
- About 90 requests a minute for a client that names itself. One request at a
  time, at least 500 ms apart. 429 and 503 carry `Retry-After`, which must be
  honoured with a little more on top. A missing song may appear later.
- Answers took 83 ms in the median and 1.15 s at most, and had 19 KB in the
  median and 46 KB at most.
- The answer is JSON with `instrumental`, `plainLyrics`, `syncedLyrics` (LRC
  lines) and `lyricsfile`. `lyricsfile` is YAML 1.2, still a draft:
  `version: '1.0'`, `metadata`, `lines` (each with `text`, `start_ms`,
  `end_ms` and `words`, each word with `text` and `start_ms`), `plain`. A
  word's text carries its own trailing space. Unquoted words that YAML 1.1
  would read as something else hit 9 of 56 files in the tests. The meaning of
  `offset_ms` is unsettled and no file had it.
- The server stores a published `lyricsfile` byte for byte as the client sent
  it. LRCGET, the main client, writes it with the npm library `yaml` 2.x and its
  default options (https://github.com/tranxuanthang/lrcget,
  `src/utils/lyricsfile.js`): texts longer than 80 columns are folded, plain or
  in either kind of quotes, and a line without words has `words: []`. Files the
  server makes itself come from Rust's `serde_yaml`.

Example with made-up text:

```json
{"id": 1, "trackName": "Paper Boats", "artistName": "Nobody", "albumName": "Examples",
 "duration": 181.0, "instrumental": false,
 "plainLyrics": "Green lamps hum\n", "syncedLyrics": "[00:12.50] Green lamps hum",
 "lyricsfile": "version: '1.0'\nmetadata:\n  title: Paper Boats\n  duration_ms: 181000\n  instrumental: false\nlines:\n- text: Green lamps hum\n  start_ms: 12500\n  end_ms: 14900\n  words:\n  - text: 'Green '\n    start_ms: 12500\n  - text: 'lamps '\n    start_ms: 13010\n  - text: hum\n    start_ms: 13640\nplain: |\n  Green lamps hum\n"}
```

### What is believed of an answer

The answer comes from the net and is treated as hostile until it has passed.

| What | Limit |
|---|---|
| Body | 1 MiB |
| `lyricsfile` | 512 KiB, `version` is `1.0`, no `offset_ms` other than 0 |
| Lines | 2000, their texts 64 KiB together, one text 1000 characters |
| Words | 20000 in a record, one word 200 characters |
| Times | whole milliseconds from 0 to 3600000 |
| Order | line starts do not go back, nor word starts within a line |
| Words and line | every line with text has words, and they spell its text |
| Text | a control character that is white space (a tab, a line break) becomes a space, the others are removed; `plainLyrics` keeps its line breaks |
| `plainLyrics` | cut at 64 KiB and at 2000 lines |

A `lyricsfile` that breaks a limit gives a record without word times. Its lines
then come from `syncedLyrics`, sorted, without times that are no number or lie
beyond an hour, and else from `plainLyrics`. A line of `syncedLyrics` with
several times is shown at each of them. A record with none of these counts
as not found.

### When it does not answer

| Answer | What the app does |
|---|---|
| 404 after both requests, 400 | Not found. Asked again after 6 hours at the earliest. |
| 429, 503 | Nobody is asked for `Retry-After` seconds plus one; 60 s if the header is missing or no whole number, an hour at most. |
| Another 4xx | A refusal: nobody is asked for 15 minutes, after a second one for the rest of the run. |
| 5xx, time-out, no connection, a body that is too large or broken | The song is tried again after 60 s, three times at most. |
| No answer for 90 s | Counts as the row above. |

While nobody may be asked, songs show TIDAL's lines at once, without the wait
of decision 7.

## The setting and its words

*Settings → Appearance → Lyrics*, first row, a switch that is off:

> **Lyrics from LRCLIB, word by word**
> Sends title, artist, album and length of songs you play while the full-screen
> player or their lyrics are open (in Flood also the main window) to lrclib.net,
> a free lyrics service that has nothing to do
> with TIDAL. Nothing about you or your account goes with them; like any
> website it sees your IP address. Words are then shown one by one where LRCLIB
> times them and they fit the sound of the song. That needs a design with a
> timeline and "Waveform of the whole song". Where TIDAL has no lyrics,
> LRCLIB's are shown.

With the setting on and *Waveform of the whole song* off, a note below it says:
"“Waveform of the whole song” is off, so words are not shown one by one."

The entry in the song's menu reads "Hide LRCLIB lyrics for this song" and, for
a song that is switched off, "Use LRCLIB lyrics for this song". The key W shows
"LRCLIB lyrics off for this song" or "LRCLIB lyrics on for this song". While
the setting is off, the menu has no such entry and W does nothing.

## Shows and does not show

For the user's test version. It shows:

- words through the waveform on the Lyrics level of Flood's full-screen player,
  for songs that LRCLIB times by word and that pass the check;
- the words from the start at an ordinary song change, and after a jump TIDAL's
  lines first, then a fade to the words once the waveform is loaded;
- the entry in the song's menu and the key W, remembered over a restart;
- LRCLIB's lines or text for a song that has no lyrics at TIDAL, in every
  design.

It does not show:

- words in Glass, Board or any design without a timeline;
- words with *Waveform of the whole song* off, for songs over 20 minutes,
  without a connection, or when the waveform could not be loaded;
- words for songs that fail the check. About 1 in 9 good songs is among them;
- only right words. In the test 1 of 21 accepted songs was about 230 ms early.
  The switch for the song is for that;
- single words lighting up in the lyrics column or the Text drawer. They show
  lines;
- anything from LRCLIB after a restart without asking again.

To try with your own songs, in Flood with the setting on:

- A song you know well, on the Lyrics level: do the words come with the
  singing? *Timing* below the setting shifts all lyrics.
- A jump to another song: TIDAL's lines first, then the fade to the words.
- A song switched off with W and on again, then the same from the right click
  on its title. A song left off stays off after a restart.
- A saved song.
- The setting off again: TIDAL's lines as before.

## Left to the builder

Names of private functions and fields, the icon of the menu entry, and the
wording of log lines.

## Words in every design

Added 2026-12-28 at the user's request: word by word in every place that shows
lyrics, Glass included.

- **Where.** The lyrics column (Glass and theme files), the single sung line
  (the main view of Flood, Board) and the *Full lyrics* drawer. The timeline
  stays as it is.
- **Look.** The sung line starts at 55 % of its brightness, which is still more
  than the lines around it have. Each word fills from left to right with a soft
  edge as it is sung, and the glow of the column comes with it. A line without
  word times lights up as a whole, as before.
- **How fast a word fills.** From its start to the start of the next word, but
  in at most 0.2 s plus 0.07 s per letter. LRCLIB gives no end of a word, so a
  word before a rest would creep. Only the start is a time from LRCLIB. Cost if
  wrong: two numbers.
- **Loading.** While the setting is on and lyrics are open, the current and the
  next song are loaded for the check without a timeline too, by the same rules:
  two seconds after the start, only while playback has what it needs, only while
  the window can be seen. A song that has its verdict is not loaded again.
  Lyrics behind Flood's wall of covers or behind the Credits do not count as
  open: nothing is loaded or asked for them. Cost if wrong: after the wall is
  closed, the words come some seconds later than they could.
- ***Waveform of the whole song*** no longer decides about the words. The switch
  for LRCLIB says what it loads, as with *Data saver*. Cost if wrong: one
  condition.
- **Who notices.** Only people with the setting on. It stays off by default.
