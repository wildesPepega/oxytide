# Six small faults

They were found while other things were built. Each is small and has nothing to do with
the others, so each gets a commit of its own in one pull request. Nothing new appears in
the app apart from the behaviour described here.

## 1. A pause ends with a click

**Cause:** the limiter behind the equalizer holds back about 2 ms of sound. `Mixer::frame`
fades out over 480 frames and then returns silence at once, so the end of the fade never
comes out. It stays in the limiter and is played when the song goes on.

**Then:** once the fade is over, the mixer passes silence through the equalizer until the
limiter is empty (`HELD_BACK` frames), and only then returns bare silence. No deck is read
meanwhile, so the song goes on at the frame where the fade ended. The same holds when the
gate closes and for a `Hush`, whose length already allows for it.

A new deck that is put in while the pause fades still begins exactly where it was put.

## 2. The last song loses its place without a connection

**Cause:** `load_current` goes on to the next downloaded song when the app is offline. That
is right for a song picked from a list. It is wrong for the song of the last session: Play
replaces it, and its place is gone from the settings too. If the app does not know yet that
it is offline, the failed request skips the song in the same way.

**Then:** a song that waits for Play stays. This covers the song of the last session, with
or without a place, and one that broke off. Play asks TIDAL again, since the connection may
be back. If it is not, the song waits at its place and the message says "Can't go on with
“…”: the connection is gone. Press Play to try again.", as it already does for a song that
broke off. Next goes to the next downloaded song, as before. A downloaded song plays.

It does not start by itself when the connection returns. By then the user may be doing
something else.

This also ends an older fault: after a start with a single song and no place, similar songs
that arrived later could start to play by themselves.

## 3. A download that asks without end

**Cause:** if TIDAL's server says that a place lies behind the end of the file (416), but
the known length says otherwise, `fetch_file` asks again at once. It never looks at whether
the song is still wanted and goes on until the app is closed. An answer that succeeds but
brings no bytes does the same.

**Then:** the length in the 416 answer counts. Where it names none, the file ends at the
place that was asked for. An answer without a single new byte counts as a failure, with the
pauses and the limit that other failures have. A song that is no longer wanted asks nothing
more.

## 4. A click beside a menu also plays a song

**Cause:** egui closes a right-click menu on a press beside it and also gives the click to
what lies there. The menu of the queue already keeps it (`shield_queue_menu`). The others
do not.

**Then:** a left press beside any open right-click menu only closes it: in song lists, on
playlists in the library, on cards and in the queue. A right click beside it opens the menu
of what lies there, as before. The wheel stays as it is.

## 5. A like is lost when the app closes

**Cause:** closing waits up to 3 seconds for changes of playlists that TIDAL does not have
yet. Likes and saved albums, playlists and mixes are not counted among them.

**Then:** they are. Without anything on its way, the app closes as fast as before. Offline,
the request fails at once, and nothing is waited for.

## 6. Something of the old account stays after signing out

**Cause:** what was asked for before signing out can arrive afterwards. Lists are held
against the last sign-out, but Home, the listening activity and the pages of artists are
not: they go back into the memory and the cache that were just emptied. The listening
activity already loaded is not forgotten at all. A renewal of the sign-in that is under way
can replace the sign-in of the next account.

**Then:** those answers are dropped and not written. Signing out forgets the listening
activity, an import that is under way and the recent searches. A renewed sign-in counts only
if it renews the one that is still in use.

Downloaded songs stay, as before; the settings can delete them. So do theme, keys, volume
and other settings of the app.

## Not part of this

- Fetching a list, a cover or a stream in a different way.
- A click beside a menu that a button opens. Those are other menus of egui.
- Escape closing the settings together with a menu above them.
- Keeping a like that could not be sent for the next start.
