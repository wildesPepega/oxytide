# Mix: transitions like a DJ's

Design, 2026-12-28. Two pull requests: first the automatic transitions, then the
editor for transitions of one's own.

## What and why

Oxytide plays songs without a gap or fades one into the next over a fixed time.
The fade knows nothing about the songs. It starts so many seconds before the end
of the file, where many songs have already faded out, and into an intro that is
quiet as well. For two songs of the user the six seconds of the fade are about
16 dB quieter than the song before.

Mix picks the place, the length and the kind of the transition from the two
songs. Spotify has something similar for playlists of one's own, with a
transition made automatically or by hand. The user wants both.

## Decided by the user

- Automatic transitions come first, for everything that plays except albums
  played in order and jams. The editor follows and works per playlist.
- The rest of this text, approved on 2026-12-28.
- Mix can also be on for single playlists while the setting is *Gapless* or
  *Crossfade* (2026-12-29, after the first listening).

## What the user sees

### First pull request: automatic

*Settings → Playback → Between songs → Transition* gets a third choice, *Mix*,
next to *Gapless* and *Crossfade*. Its help reads: "Songs change like in a DJ
set: on the beat where the tempo allows it. Quiet endings may be cut short."
Gapless stays the default.

The page of a playlist, of the liked songs or of one of TIDAL's mixes has a
*Mix* switch, and so does the menu of its cover. With it, the songs are mixed
while that list plays, whatever the setting says. Albums and artists do not have
it, and while the setting is *Mix* it is hidden, because everything is mixed
then. Oxytide keeps the chosen lists in its settings on this computer.

A transition is one of these:

| Kind | What is heard | When it is chosen |
|---|---|---|
| Blend | The beats lie on each other. Volume crosses slowly, the bass changes hands on one beat in the middle. | Tempo fits, keys fit |
| Rise | The beats lie on each other. The old song loses its low end, the new one opens up. | Tempo fits, keys do not or are unknown |
| Drop | The intro of the new song runs under the end of the old one. The old one stops on the beat with which the new one gets loud. | Tempo does not fit, the new song has a beat at its beginning and a quiet intro of 3 to 20 s |
| Echo | The old song stops on a beat and rings out, the new one starts. | Tempo does not fit, the old song has a steady beat at its end |
| Crossfade | A crossfade of the length set for it, but before the old song has faded out. | No steady beat |

Blend and Rise take 8 bars, or 4 if one of the songs leaves no room for 8. Eight
bars are 32 beats, the phrase that transitions of real DJ sets are counted in.

Mix never leaves out more than 30 s at the end of a song or 20 s at the
beginning. It keeps out of the singing: two voices do not overlap, and no line
is cut off, as far as TIDAL's or LRCLIB's lyrics say when lines are sung. The
crossfade is the last way out and does not look at the singing.

There is no transition, and the next song follows without a gap:

- between two songs of one album that follow each other there (same album, next
  track number)
- when a single song repeats (it is loaded again, as today)
- in a jam, where every member has to hear the same frame
- after a jump to a place inside or shortly before the transition

A skip by hand changes the song at once, as today. If the analysis of one of the
songs is not there, Mix uses the crossfade with the length that is set for it.

### Second pull request: the editor

On the page of a playlist of one's own, with Mix on, a small button between two
songs opens the editor for that pair:

```
 The first song                111 BPM  6B
 ▂▅▇▇▆▇▇▅▇▇▆▇▇▅▃▂▁            ← drag to move
              ▁▂▂▃▇▇▆▇▇▅▇▇▆▇▇▅
 The second song                86 BPM  6A

 Auto  Fade  Blend  Rise  Drop  Echo
 Length   2   4   8   16 bars
 Volume ───╲╱───   Bass ───┘└───   Filter ──╱──
 ▶ Listen          Back to automatic      Done
```

- Both waveforms show beats and bars. Dragging one moves the place in that song
  and stops at beats. With Alt it moves freely.
- *Fade*, a crossfade on the beat, is only offered here.
- Volume, bass and filter are curves with up to six points for each song. A kind
  is a set of such curves, and changing a point makes the transition one's own.
- *First beat* moves the bars of a song by one beat, for songs where Oxytide
  counted wrong. The correction belongs to the song and holds everywhere.
- *Listen* plays from 8 seconds before the transition to 8 seconds after it.
  Afterwards the song that was playing is there again, paused, where it was.

A transition belongs to the playlist and the two songs, in this order. It is
used whenever the two follow each other while that playlist plays, with shuffle
too. Pairs without one stay automatic. TIDAL has no place for this, so the
transitions stay on the computer and others do not see them. The editor says so.

The songs of the playlist show their tempo and key while Mix is on. Sorting a
playlist by them is not part of this.

## What was measured

Throwaway probe, 21 free songs with known tempo, then two songs of the user.

- Fitting a steady beat to the onset curve of `src/onsets.rs` works. With the
  known tempo as a hint, 19 of 21 songs kept to the grid; the other two have no
  steady beat, and it shows: pieces of 16 s disagree with the whole.
- Without a hint the tempo was right for 17 of 21. The rest were off by a simple
  ratio. TIDAL's public API description lists `bpm`, `key` and `keyScale` for
  tracks. Whether the app gets them has not been tried.
- One song of the user has a clear pulse, but some pieces fit the grid a quarter
  or half a beat off. One number for the whole song would call it unsteady. Only
  the stretch around the transition has to fit.
- The first beat of a bar cannot be told from the sound: the best of five
  methods was right for 11 of 21, judged by where the songs begin. Counting bars
  back from the first loud part agreed with the structure of both songs of the
  user, counting from the first sound with only one.
- Share of onsets on the beat against chance, first and last 60 s of 28 free
  songs and both songs of the user: 1.7 to 7 for songs with a steady beat, 1.3
  and 1.4 for the one without, 0.9 to 1.2 for a wrong tempo. The song
  above has 1.7 at its beginning and 2.1 at its end.
- In the mixes that could be measured, the beats of both songs met within 3 to 8
  ms.

The numbers come from few songs. Before the first pull request opens, 50 of the
user's most played songs go through the analysis in the app, and the user
listens to a selection. A wrong beat is worse than no beat: when in doubt,
the choice falls to Echo or the crossfade.

## What others do

Spotify does not say how Mix works. This comes from papers and from open source
extensions that drive it.

- Songs are matched up to about 8 % apart in tempo. In 1,557 real DJ mixes 86 %
  of the songs were changed by less than 5 %, 94.5 % by less than 10 % (Kim et
  al., 2020). Keys were almost never changed, so Mix does not shift pitch
  either.
- Beyond that limit one extension plans the transition without a beat, keeps it
  short and ends the old song with echo or reverb. Drop and Echo are the same
  idea.
- In a listening test with 103 people the place of the transition decided more
  than its kind (DJustify, 2026). The same paper counts cut lines, two voices at
  once and an entry in the middle of the intro as faults.
- Rules for places in dance music (Zehren et al., 2020) look for a change in
  rhythm, loudness or harmony at the start of a group of four bars. They reached
  86 % precision there. Mix uses loudness and groups of four bars from this.
- Other systems find beats with neural networks (madmom, Beat This!). That could
  also find the first beat of a bar, but adds a model and its runtime to the app.
  It stays an option if the test with 50 songs fails.

## How it is built

### Analysis: `src/beat.rs`

`beat::Shape` holds what a transition needs to know about a song: tempo, time of
one beat, first beat of the bars, how well the grid fits in the first and the
last 60 s, the beat with which the first loud part begins and the one with which
the last ends. How well it fits is the share of the
onsets' weight within 30 ms of a beat, divided by the share that chance would
give. From 1.6 on a song has a beat there, from 2.0 on it is steady enough for
Blend and Rise. It is worked out from the envelope and the onset curve, both
of which `envelope::Loader` can produce, and from the bass, for which the loader
gets a second curve below 150 Hz. Today it makes onsets only for songs whose
LRCLIB words are being checked, so a missing `Shape` becomes a reason of its own
to load a song. It also takes TIDAL's tempo as a hint, if there is one.

- *Loud* is within 4 dB of the song's median level for at least 8 beats.
- The end of the last loud part is moved back to the first beat of a bar. Where
  a song fades out, that is the bar in which the level begins to fall. If that
  leaves out more than 30 s, the end of the file counts.
- A grid half a beat off is noticed by the bass and the first sound, and moved.

A `Shape` is a few dozen bytes. It is kept in the cache folder, so a song is
analysed once. Today the loader works only while the window shows waveforms.
With Mix on it also works with the window hidden, for the current and the next
song. With *Data saver* on, Mix fetches nothing extra: saved songs and songs
with a kept `Shape` get transitions, the others the crossfade.

### Choice: `src/transition.rs`

`plan` takes both shapes, the keys and the setting and returns a `Plan`: where
the old song is left, where the new one begins, how long both sound, how fast
the new one runs at first, and three curves for each song. It has no side
effects, so the table above is tested directly.

- Blend and Rise end with the last loud bar of the old song and the bar in which
  the new one gets loud. If that would skip more than 20 s of the new song, it
  enters at its first sound.
- Drop and Echo start the new song at its first sound.
- A place inside a sung line moves by whole bars, first towards the end of the
  song. After four bars without a free place the choice falls to Echo or
  Crossfade.

Tempo fits up to 8 % apart, counting half and double. Keys fit if they are
equal, relative, or a fifth apart.

### Playback: `src/audio`

- The mixer already has a deck that plays, one that waits and one that fades,
  and begins a crossfade on an exact frame. The crossfade becomes a plan: each
  deck follows its curves for volume, bass and filter. For Echo the mixer has
  one delay line, allocated when Mix is switched on, that repeats the last beat
  of the old song three times, quieter each time. Filters run only during a
  transition. Outside of one the samples stay untouched.
- The new song is stretched in its decoder thread, before the ring, with the
  pitch kept and no new dependency. It plays unchanged and jumps by a few
  milliseconds now and then. For each jump, the thread looks 0.4 s ahead for the
  moment and the place where it is heard least, away from drum hits. The song
  runs at the tempo of the old one during the transition and returns to its own
  over the next 8 bars.
- A stretched deck tells which place in the song each written frame came from.
  Position, lyrics, waveform and scrobbling go by that, not by the frames
  played.
- The new song's decoder starts at the planned place. `preload` and `Started`
  assume 0:00 today and get the real place.
- The sum of both songs can exceed full scale. During a transition the limiter
  of `eq.rs` is switched on; its delay is in the path already.
- Both songs share the output's rate, as with the crossfade today. With Mix on a
  song at another rate is therefore resampled. *Signal path* shows it, and the
  help of the setting says so.

A new plan needs a new decoder, because the next song's ring is already filled
at the planned tempo. A plan is therefore made when the next song is loaded, and
again when the queue, the setting or a late `Shape` changes it, up to 10 s
before the transition. After that it stands. If the next song changes then, it
follows without a transition.

### The app and the display

Today the engine moves on to the new song when the overlap begins. With Mix the
old song stays the current one until the new one takes over: when it becomes the
louder one, for Drop on the beat of the change. Position, seeking and errors
belong to the current song until then. A jump during the overlap ends the
transition and lands in the song that is shown. Cover, title, lyrics and
presence change at the takeover, and `Started` carries the place the new song
has reached.

`Listen` counts a song for scrobbling once half of it, or 240 s, was heard.
That
stays. By itself Mix leaves out 50 s at most, so only songs shorter than 100 s
can miss it. A transition made by hand can leave out up to half of a song, and
such a song may not count.

The timeline of the detail view lays whole songs end to end. With Mix the
playhead glides over the parts that are left out. Drawing the overlap itself
comes with the editor.

### Transitions of one's own

`mixes.json` next to the settings, written like them (`fsx::write_private`). A
key is playlist, song, next song; `playing_from` already holds the playlist's
id. An entry that cannot be read is left out and kept in the file. Corrections
of the first beat are in the same file.

*Listen* runs as a preview of its own: its events do not reach scrobbling,
presence, the resume position or the lyrics. Opening the editor loads and
analyses both songs if that has not happened.

## Approaches

- **Playing it live in the mixer (chosen).** Seeking, pausing and a queue that
  changes work as they do now. Needs curves in the mixer and a time map.
- **Rendering the overlap ahead as a piece of its own.** Simpler sound code, but
  every change of volume normalisation, queue or position means rendering again,
  and there are two more seams to hide.
- **Libraries for beat and stretching.** `stratum-dsp` finds tempo, beat and
  key, `signalsmith-stretch` stretches. The first repeats an analysis Oxytide
  already has, the second brings C++ into the build. Both stay an option if the
  test with 50 songs fails.

## Not part of this

Mixing live by hand, more than two songs at once, vocals or drums separated,
sorting by tempo and key, transitions in jams, and sharing transitions or
learning from those of others. Everything is worked out on the user's computer.

## Risks

- The tempo is wrong and beats clash. Hence the test with 50 songs, the check
  around the transition and the ways out that need no common beat.
- TIDAL's tempo and key do not reach the app. Then tempo comes from the analysis
  alone, and keys are unknown: Blend never comes up by itself, Rise does.
- Someone misses the end of a song. Gapless and Crossfade leave it whole, and in
  the editor the place can be moved.
