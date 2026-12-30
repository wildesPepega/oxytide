# Keys and commands

Status: outline approved on 2026-12-30 (fixed keys and commands, "A" below).

## Why

Liking the song that plays, shuffle, repeat, the queue and the way back need the
mouse. From outside the window there is no way at all to like a song: media keys
and MPRIS do not know it, and the command line can only play, pause and skip.
Someone who keeps Oxytide on another workspace has to go there for each heart.

## Goals

1. The common actions have a key in the window.
2. The current song can be liked from anywhere.
3. The keys are easy to find in the app.

Not part of this: keys that can be changed, going to the song that plays, seeking
from the command line, likes over MPRIS, changes through the HTTP API (it stays
read-only), a like button in the overlay page.

## Approaches

- **A, chosen: fixed keys and more commands.** The page "Shortcuts" in the
  settings lists the keys already and gets the new ones.
- **B: keys that can be changed in the settings.** Needs fields that record a
  key, a rule for two actions on one key, and a way back. It can follow later.
- **C: commands only.** Small, but the window stays as it is.

## Keys

| Key | Does | Says |
|---|---|---|
| L | likes the current song, or takes the like back | "Added to your liked songs" / "Removed from your liked songs" |
| S | shuffle on / off | "Shuffle on" / "Shuffle off" |
| R | repeat: off, all, this track | "Repeat: off" / "Repeat: all" / "Repeat: this track" |
| Q | opens the queue, or closes it | |
| Alt + ← / → | back / forward, like the side buttons of the mouse | |
| ? | opens the settings at "Shortcuts" | |

- They work where F and Ctrl + , work today: signed in, with no dialog, no
  settings and no transition editor open, not while typing, and not in the
  Winamp look, which has its own S, R and L.
- A key that is held down counts once.
- The letters need to be pressed alone. With Ctrl, Alt or Cmd they do nothing.
- Alt + ← does not also seek, and Ctrl + ← still goes to the previous song.
- L does nothing without a song. In a jam S and R change the room, as the
  buttons do, and the message tells what was asked for.
- Q does what the button of the queue does in that design: the panel, the drawer
  or the level of the covers. It closes whichever of them is open.
- The tooltips of shuffle, repeat, the queue and the heart in the player name
  their key, as those of mute and the full-screen player do already. The entries
  of the "…" menu do not.

## Commands

| Command | Does |
|---|---|
| `oxytide --like` | likes the current song, or takes the like back |
| `oxytide --shuffle` | shuffle on / off |
| `oxytide --repeat` | the next repeat mode |
| `oxytide --mute` | mute on / off |
| `oxytide --volume 40` | sets the volume, in percent |
| `oxytide --volume +5`, `--volume -5` | louder, quieter |

- Like the commands today they go to the running instance. If none runs, they do
  nothing and start nothing.
- The volume stays between 0 and 100. A value that is missing or not a whole
  number prints what is wrong to stderr and ends with exit code 2, and nothing is
  sent.
- Without a song, or signed out, `--like` changes nothing and says "Nothing is
  playing".

## Feedback outside the window

`--like`, `--shuffle` and `--repeat` cannot be seen or heard from another
workspace. On Linux they send a desktop notification, with the words of the table
above; for a like its second line is the title and the artist of the song. A new
notification takes the place of the last one on desktops that support it, so
pressing a key several times does not pile them up. The message in the window
appears too. Volume and mute send none.

Windows and macOS have no notifications in Oxytide today, and this adds none.
There only the window tells.

## Tray

The menu of the tray icon gets an entry between "Previous track" and "Quit":
"Like this song", or "Remove from liked songs" if it is liked. Without a song it
is greyed out. It answers with the same notification as `--like`. The simple icon
for old X11 trays has no menu and stays as it is.

## API

`track` and `next` in `/api/now` and `/overlay.json` get `"liked": true` or
`false`. It follows within a second when a heart is changed, in the app or on
another device once Oxytide has noticed it.

## What stays

- One place turns an action into its effect, and the button, the key, the command
  and the tray all go through it.
- With no key pressed, the window costs nothing more. No crate is added.

## Checks

- Tests for each key: its effect, held down, with other modifiers, while typing,
  in a dialog, in the settings, in the Winamp look; Q in Glass, Flood and Board.
- Tests for reading the command line and for each message to the running instance.
- In a headless desktop with a private D-Bus: each command against the finished
  app, with the window shown and with the window closed to the tray, and the
  notifications that arrive.
- Pictures of the page "Shortcuts" in Flood and Glass.
