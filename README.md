<p align="center"><img src="assets/icon.png" width="112" alt="Oxytide logo"></p>

<h1 align="center">Oxytide</h1>

<p align="center">
  <b>A fast, native TIDAL client for Linux, Windows and macOS.</b><br>
  Written in Rust. No Electron, no web view: one small program.
</p>

<p align="center">
  <a href="https://github.com/wildesPepega/oxytide/releases/latest"><img src="https://img.shields.io/github/v/release/wildesPepega/oxytide?label=release&color=a6e3a1" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20%C2%B7%20Windows%20%C2%B7%20macOS-89b4fa" alt="Linux, Windows and macOS">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-f5c2e7" alt="GPL-3.0"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#features">Features</a> ·
  <a href="#themes-and-api">Themes and API</a> ·
  <a href="#credits">Credits</a>
</p>

<p align="center">
  <img src="docs/screenshots/flood.jpg" width="92%" alt="Oxytide as it starts: a playlist and the lyrics on the dark colour of the cover, the title of the song in large letters, and the light colour flooding in from the left">
</p>

> [!NOTE]
> **Unofficial.** Oxytide is not affiliated with, endorsed by or connected to TIDAL. "TIDAL" and the TIDAL logo are trademarks of their respective owners. You need your own TIDAL subscription.

## Features

**Listening**

- **Hi-Res Lossless:** the best quality TIDAL has for each song, up to 24-bit/192 kHz. Songs start while they are still loading. *High* and *Data saver* are there for slow connections.
- **Gapless, crossfade or Mix**, volume normalization from TIDAL's loudness data, and a 10-band parametric equalizer with presets. With Mix, songs change like in a DJ set: on the beat where the tempo allows it. You can have it everywhere or only in the playlists you pick. In your own playlists you can also change each transition by hand; these stay on your computer because TIDAL has no place for them, so others do not hear them.
- **The queue:** it is still there after a restart. You can drag its songs into another order, take a change back with *Undo* or Ctrl+Z, and save the whole queue as a new playlist. It also names the list you started it from; click the name to go to the current song in that list.
- **Sleep timer:** in the menu of the settings button. The music fades out and pauses after 15 to 60 minutes, or it stops at the end of the song and the next one waits for you.
- **Your playlists:** drag a song to another place, or use its menu to move it to the top or the end. You can select several songs in a playlist, an album, a mix or your liked songs, then play them next, add them to the queue or to a playlist, or remove them from your own. Songs and whole albums can also start a new playlist. *Undo* or Ctrl+Z takes back a move or a removal.
- **Sorting:** sort a playlist, an album, a mix or your liked songs by title, artist, album, length, date added, tempo or key, in either direction. The list also plays in that order, and Oxytide remembers it for each list on your computer.
- **Explicit songs:** a small "E" after the title marks them in lists, in the search and on artist pages.
- **Your library:** save playlists, mixes and albums to it, or take them out again. TIDAL's own apps show the same library.
- **Following artists:** press *Follow* on the page of an artist, or choose it in the artist's menu. *Following* on the page, or *Stop following* in the menu, takes it back. The artists you follow are in your library, sorted by name: below the playlists in Glass, and in Flood as a wall of round pictures behind the word *Artists*. TIDAL's own apps know whom you follow too.
- **Downloads:** albums, playlists and songs for offline listening, stored encrypted for your account.
- **Links:** paste a TIDAL, Spotify or YouTube link into the search and it opens on TIDAL. Public Spotify playlists can be imported as TIDAL playlists.
- **Jams:** listen to one queue together with friends, everyone can play, pause, skip and add songs. Join with a 16-character code, on your network without any server, or over the internet through the built-in server or a [server you run yourself](docs/jam-server.md). With *Connect directly* (beta), friends connect straight to whoever started the jam and the server only introduces them.
- **Your listening history:** your most played songs of every month and year as playlists, and your Rewind in December. It all comes from TIDAL; Oxytide records nothing itself.

**Looks**

- **Flood:** the look Oxytide starts with. The window has two colours from the cover, and the light one floods in from the left as the song goes on. Glass, the look of Oxytide up to version 1.5.0, is in *Settings → Appearance*.
- **Full-screen player:** in Glass, and in themes that ask for it, the cover is a 3D plate that tilts towards your mouse and is mirrored on the floor below. A new song takes over the cover with one of a dozen effects, from a gentle wave to an explosion. Synced lyrics and credits sit beside it.
- **Colours from the cover:** accent, panels and menus take the colours of the playing cover. You can also use a [theme of your own](API.md#themes), from a few colours to a whole design.
- **Animated covers** play in the full-screen player when TIDAL has a video for the album, except where it shows the cover as a relief, as in Flood.

**On your desktop**

- **Media keys and media widgets** (MPRIS on Linux, where volume, shuffle and repeat can be set too; the media overlay on Windows, Now Playing on macOS), a tray or menu bar icon, and `tidal:` / `spotify:` links that open in the app.
- **A message for each new song** (Linux): switch on *Show each new song* in *Settings → System*. Your desktop then shows title, artists and album of each song that begins while the window is not in front.
- **Discord Rich Presence** with cover, progress and texts of your own.
- **Stream overlay:** a now-playing card for OBS, with the waveform of the song unless you pick another look, and the line being sung above it if you switch on *Lyrics*. Six themes come with it, and you can [write your own](API.md#overlay-themes) in CSS. A small local JSON API also has the lyrics.
- **Updates itself:** it checks GitHub for new releases and installs them after verifying their checksum.

<p align="center">
  <img src="docs/screenshots/flood-detail.jpg" width="32%" alt="The full-screen player of Flood: the cover as a relief of blocks above the waveform of the song with the lyrics in it">
  <img src="docs/screenshots/flood-playlists.jpg" width="32%" alt="Flood with the playlists open as a wall of covers; the large title names the one under the mouse">
  <img src="docs/screenshots/equalizer.jpg" width="32%" alt="The equalizer with presets and the response of its bands">
</p>

<p align="center"><sub>Everything in these pictures is made up (the app's demo mode); no account or TIDAL content is shown.</sub></p>

## Install

**Linux and macOS:** one line, no root needed:

```sh
curl -fsSL https://raw.githubusercontent.com/wildesPepega/oxytide/main/install.sh | bash
```

On Linux this puts the latest release in `~/.local/bin/oxytide` and adds a menu entry, the icon and the link handler. It needs ALSA (`libasound`), which every desktop distribution has. You can also use the AppImage from the [latest release](https://github.com/wildesPepega/oxytide/releases/latest) instead: make it executable (`chmod +x oxytide-x86_64.AppImage`), then start it.

**Windows:** download `oxytide-windows-x86_64.exe` from the [latest release](https://github.com/wildesPepega/oxytide/releases/latest) and run it. On its first start it installs itself to `%LOCALAPPDATA%\Programs\Oxytide`, with a Start menu entry and an entry in *Installed apps*. To keep it where it is (on a USB stick, say), put an empty `portable.txt` next to it.

**macOS** (11 or newer, Apple silicon and Intel): the same line as on Linux puts `Oxytide.app` in your Applications folder. You can also download `oxytide-macos-universal.zip` from the [latest release](https://github.com/wildesPepega/oxytide/releases/latest) and drag `Oxytide.app` to Applications. Oxytide is not notarized by Apple, so macOS refuses the downloaded app on its first start: open *System Settings → Privacy & Security* and click *Open Anyway* next to Oxytide (once; updates install without asking). The install line does not need this step.

**Nix** (NixOS, nix-darwin or Nix with flakes anywhere): `nix run github:wildesPepega/oxytide` starts it. On NixOS, add the flake to your inputs, import `oxytide.nixosModules.default` and set `programs.oxytide.enable = true;`. The NixOS firewall blocks jams on the local network; `programs.oxytide.openFirewall = true;` lets them through. With nix-darwin or home-manager, put `oxytide.packages.${pkgs.stdenv.hostPlatform.system}.default` into `environment.systemPackages` or `home.packages`, or apply `oxytide.overlays.default`, which adds `pkgs.oxytide`. Nix installs the program from the latest release. It doesn't update itself: `nix flake update` brings the new version. To build the main branch from source instead, use the package `oxytide-source` (on NixOS `programs.oxytide.package = oxytide.packages.${pkgs.stdenv.hostPlatform.system}.oxytide-source;`). ARM Linux has no finished program, so Nix always builds it from source there. A tag such as `github:wildesPepega/oxytide/v1.5.0` pins a release (the first with the flake is 1.5.0) and is also built from source. On macOS the package contains `Oxytide.app`. On Linux outside NixOS, OpenGL programs from Nix need [nixGL](https://github.com/nix-community/nixGL) to find the graphics driver. The flake also has the jam server (`.#jam-server`, or `.#jam-server-source` to build it).

**Signing in:** Oxytide shows a code and opens TIDAL's login page in your browser; confirm there, and you are in. Your password never touches Oxytide, and your login stays on your computer (`settings.json` in `~/.config/oxytide/`, `%APPDATA%\oxytide\` or `~/Library/Application Support/oxytide/`).

<details>
<summary><b>Keyboard</b></summary>

| | |
| --- | --- |
| Space | Play / pause |
| Ctrl + → / Ctrl + ← | Next / previous song |
| → / ← | Seek 10 seconds forward / back |
| ↑ / ↓ | Volume up / down |
| M | Mute |
| L | Like the current song, or take the like back |
| S | Shuffle on / off |
| R | Repeat: off, all, this track |
| W | LRCLIB lyrics for this song on / off |
| Ctrl + Z | Undo a change of the queue or of a playlist |
| Ctrl + click | Select a song of a list |
| Shift + click | Select the songs up to this one |
| Ctrl + A | Select all songs shown in a list |
| Ctrl + F or / | Search |
| Ctrl + , | Settings |
| F | Open or leave the full-screen player |
| Q | Open or close the queue |
| J | Go to the song that plays in its list |
| Alt + ← / Alt + → | Back / forward |
| ? | The list of shortcuts in the settings |
| Esc | Close what is on top: a menu, the drawer, the full-screen player, the wall of playlists, mixes or artists. Then end the selection of songs |

The keys work anywhere in the window, except while you type in a field. The Winamp look has its own keys.

</details>

<details>
<summary><b>Command line</b></summary>

| | |
| --- | --- |
| `oxytide <link>` | Open a TIDAL, Spotify or YouTube link (in the running instance, if there is one) |
| `oxytide --show` | Show the window of the running instance (or start) |
| `oxytide --play-pause`, `--next`, `--previous` | Control the running instance |
| `oxytide --like` | Like the current song, or take the like back |
| `oxytide --shuffle`, `--repeat` | Shuffle on or off, or the next repeat mode |
| `oxytide --mute` | Mute on or off |
| `oxytide --volume 40`, `--volume +5`, `--volume -5` | Set the volume in percent, or change it |
| `oxytide --quit` | End the running instance |
| `oxytide --register` | Linux: add the menu entry and icon |
| `oxytide --no-install` | Windows: run from where the file is |
| `oxytide --uninstall` | Windows: remove the installed copy and its entries (settings and downloads stay) |

`--play-pause`, `--like` and the other controls go to the running Oxytide. When none is running, they do nothing. On Linux, `--like`, `--shuffle` and `--repeat` also send a desktop notification, so you can see what happened from another workspace. Bind a command to a key of your desktop to use it from anywhere, for example in Sway or i3:

```
bindsym --release $mod+Shift+f exec oxytide --like
```

With `--release` the command runs once, when you let go, however long you hold the keys.

`RUST_LOG` sets how much is logged (default `warn,oxytide=info`).

</details>

<details>
<summary><b>Build from source</b></summary>

```sh
git clone https://github.com/wildesPepega/oxytide
cd oxytide
cargo build --release
```

The program ends up in `target/release/oxytide`; `oxytide --register` adds the menu entry. On Linux you need the ALSA development headers (`libasound2-dev` or `alsa-lib`). Windows builds are cross-compiled with `cargo build --release --target x86_64-pc-windows-gnu` (MinGW). On a Mac, `scripts/build-macos.sh` builds `Oxytide.app` into `out/macos/` (it needs rustup and the Xcode command line tools). With Nix, `nix develop` opens a shell with everything the build needs, and `nix build .#oxytide-source` builds the package.

`cargo build --release --no-default-features` leaves out the animated covers and with them the H.264 decoder; with Nix, `oxytide-source.override { animatedCovers = false; }` does the same.

How a release is made: [docs/releasing.md](docs/releasing.md).

Debug builds have a demo mode with made-up music: `OXYTIDE_DEMO=1`. Use throwaway `XDG_CONFIG_HOME`, `XDG_CACHE_HOME` and `XDG_DATA_HOME` with it (on macOS a throwaway `HOME`), so your own settings stay untouched.

</details>

## Themes and API

Oxytide can be restyled with **themes**: small text files, no code. A theme can change a few colours, or be a whole design with its own arrangement, fonts and corners. Two designs are built in: **Flood**, the look Oxytide starts with, and Glass, its look up to version 1.5.0. Flood shows the window in two colours from the cover. The light one floods the window from the left as the song goes on, and its edge moves with the music. Its full-screen player opens from that edge and shows the cover as a relief of blocks that move with the music, above the waveforms of the queue with the lyrics in them. With *Settings → Appearance → Motion* on *Calm*, the edge is a straight line and the blocks no longer move with the music. To draw the waveform of a whole song, Oxytide loads the current song and the next one a second time in the lowest quality (about 3 MB each) while that player is open; *Waveform of the whole song* in the same place switches this off. With *Data saver* as the streaming quality, only songs you have downloaded get it. With the lyrics from LRCLIB on, neither stops the loading, because it is needed to check the words. With *Mix* between songs, Oxytide loads the same two songs to find their beat, also while that player is closed; only *Data saver* stops that. A theme of the stream overlay with a waveform loads them too, while the overlay is open. Flood needs OpenGL 3.3 or OpenGL ES 3.0 and looks like Glass without it.

Oxytide can also show the lyrics word by word, in every design. *Settings → Appearance → Lyrics → Lyrics from LRCLIB, word by word* is off at first. With it on, Oxytide sends the title, artist, album and length of songs you play while the full-screen player or their lyrics are open (in Flood that includes the main window), or while an overlay with lyrics is open or another program asks the local API for lyrics, to [lrclib.net](https://lrclib.net), a free lyrics service that has nothing to do with TIDAL. Words light up one by one where LRCLIB has a time for each and those times fit the sound of the song. To check that, Oxytide loads a small version of the current and the next song, about 3 MB each. Other songs keep TIDAL's lines, and where TIDAL has no lyrics, LRCLIB's are shown. W or the song's menu switches LRCLIB's lyrics off for a single song. [API.md](API.md#lyrics-word-by-word) has the details.

*Copy this theme* in *Settings → Appearance* gives you one to start from, and changes show up when you save the file. The stream overlay has themes of its own, one CSS file each, under *Settings → Overlay & API*. [API.md](API.md#whole-designs) describes the format of the app's themes, the [overlay themes](API.md#overlay-themes) and the local API; [`examples/themes/`](examples/themes/) has more themes: Board, Sidecar, Songbook and Marquee as whole designs, and three colour themes.

<p align="center">
  <img src="docs/screenshots/now-playing.jpg" width="48%" alt="The full-screen player of Glass: a 3D cover that tilts towards the mouse, with its reflection, and synced lyrics">
  <img src="docs/screenshots/cover-transition.jpg" width="48%" alt="The wave transition of Glass from one cover to the next; the colours of the app follow the cover">
  <img src="docs/screenshots/board.jpg" width="48%" alt="Board, a theme file from the examples: light and square, with the player bar at the top and the playlists on the right">
  <img src="docs/screenshots/songbook.jpg" width="48%" alt="Songbook, a theme file from the examples: light, with the lyrics beside the playlist">
</p>

Release notes, with what changed in each version, are on the [releases page](https://github.com/wildesPepega/oxytide/releases).

## Credits

- **[SONE](https://github.com/lullabyX/sone) by lullabyX**: Oxytide builds on the work of this TIDAL desktop application. The TIDAL login flow (device authorization and the client configuration) and the way streams are resolved so that music playback works are taken from SONE. Thank you!
- **[linkhop](https://github.com/paul-wtf/linkhop) by [paul-wtf](https://github.com/paul-wtf)**: the link conversion service Oxytide uses to open and share links across TIDAL, Spotify and YouTube. Thank you!
- [egui / eframe](https://github.com/emilk/egui), [symphonia](https://github.com/pdeljanov/Symphonia), [rubato](https://github.com/HEnquist/rubato), [rtrb](https://github.com/mgeier/rtrb), [cpal](https://github.com/RustAudio/cpal), [RustCrypto](https://github.com/RustCrypto) (XChaCha20-Poly1305, HKDF), [x11rb](https://github.com/psychon/x11rb), [wayland-rs](https://github.com/Smithay/wayland-rs), [discord-rich-presence](https://crates.io/crates/discord-rich-presence), [souvlaki](https://github.com/Sinono3/souvlaki), [ksni](https://github.com/iovxw/ksni), [tray-icon](https://github.com/tauri-apps/tray-icon), [Phosphor icons](https://phosphoricons.com/) and [reqwest](https://github.com/seanmonstar/reqwest), and [OpenH264](https://github.com/cisco/openh264) (via the [openh264](https://crates.io/crates/openh264) crate, built from source) with the [mp4](https://crates.io/crates/mp4) crate for the animated covers. H.264 can be subject to patent licensing in some countries; if that matters to you, build without the animated covers (see *Build from source*).
- **[Radiant Lyrics](https://radiant-lyrics.org) by [meowarex](https://github.com/meowarex/TidaLuna-Plugins)**: the *Wave* cover transition (a glowing wave with ripples sweeping across the cover) is a port of its cover swap shader, which in turn is based on the DJ cover transitions by [visiuun](https://github.com/visiuun/tidaluna-plugins). Based on [Radiant Lyrics](https://radiant-lyrics.org) by meowarex. Thank you!
- The fonts of the Flood theme: Unbounded by the [Web3 Foundation](https://web3.foundation/) and [Onest](https://github.com/googlefonts/onest) by The Onest Project Authors, both under the SIL Open Font License. The licence texts are in [`assets/fonts/`](assets/fonts/).
- The TIDAL name and logo belong to TIDAL.

## License

[GPL-3.0](LICENSE) for the Oxytide code (up to and including 0.6.6 it was MIT; it changed because the *Wave* transition is derived from the GPL-3.0 project Radiant Lyrics, see Credits). TIDAL content and services are subject to TIDAL's own terms.
