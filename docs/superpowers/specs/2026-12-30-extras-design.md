# Sleep timer, song messages, following artists

Three things that TIDAL's own app or other players have and Oxytide lacks. They do not
depend on each other.

## 1. Sleep timer

The menu of the settings button gets the entry **Sleep timer**. It can be reached in every
theme. It opens a list: 15 minutes, 30 minutes, 45 minutes, 60 minutes, End of the song.
While a timer runs, the entry says how long it still takes ("Sleep timer · 23 min" or "Sleep
timer · end of the song"), and the list begins with "Turn off".

- **Minutes:** when the time is up, the music fades out over 15 seconds and then pauses.
  Play goes on at that place at the usual volume. The volume shown does not move. Until the
  fade is over, the app shows the song as playing.
- **End of the song:** the song plays to its very end, without a crossfade or a mix into the
  next one. The next song is then there, paused at its beginning. With "repeat one" it is
  the same song. The timer belongs to the song that is playing when it ends, so skipping
  does not turn it off.
- Choosing a time says so in a message: "The music stops in 30 minutes", "The music stops
  after this song". A new choice replaces the old one.
- Play, Pause, a seek, another song or a change of the volume during the fade ends the fade
  and the timer: somebody is awake. The volume is back at once.
- If the music is already paused when the time is up, nothing happens and the timer ends.
- Closing Oxytide or signing out ends it. It is not kept for the next start.
- In a jam the entry is there but cannot be chosen, since Pause there stops the music for
  everyone. Joining a jam ends a running timer.

The fade happens in the mixer, frame by frame, because the app may be hidden and then wakes
up only now and then. It is the ramp of a pause, only longer.

## 2. A message when the song changes

Settings → System → Desktop gets the switch **Show each new song**, with the help text "A
message of the desktop with title and artist, while the window is not in front." It is off
by default and only there on Linux, where Oxytide can send such messages.

- It comes when a song begins to sound, by itself or because someone asked for it, for
  example with a media key. Going on after a pause is no new song.
- It does not come while the window has the focus.
- Title of the message: the song. Text: artists and album.
- A new one replaces the last one, so skipping through a list leaves one message.
- Messages about commands (`oxytide --like`) keep a place of their own.
- In a jam it comes for the songs of the room too.

## 3. Following artists

The page of an artist gets the button **Follow** beside "Shuffle", which says **Following**
once it is on. A second click takes it back. The heart is the one that "Save" has on other
pages. The menu of an artist (search, library) gets the same entry; once the artist is
followed it says **Stop following**. If TIDAL refuses the change, the button goes back and a
message says why.

The artists followed are part of the library:

- **Glass and other themes with the library as a list:** after playlists, mixes and albums,
  under a line with the word "Artists". Round picture, name, "Artist" below it.
- **Flood and other themes with words:** the word "Artists" after "Mixes" opens a wall of
  round pictures. A theme file asks for it with `artists` in `show`. Where a theme leaves it
  out, the word is in the menu of the settings button, as "Mixes" is.
- In both, they are sorted by name. A click opens the page of the artist, Play plays the
  popular tracks.
- Without any, the list has no "Artists" and the wall says "You do not follow any artists
  yet. Open the page of an artist and press Follow."

They are read together with the saved lists, kept for the next start and read again at the
same times. TIDAL's requests are the ones that its web player uses:
`users/{id}/favorites/artists` to read (in pages), `POST` with `artistIds` to follow,
`DELETE …/{artist}` to stop.

## Not part of this

- A sleep timer with a time of its own, or one that closes Oxytide or turns off the computer.
- Messages with a cover, or with buttons.
- News about releases of the artists followed.
