//! Desktop integration: media keys / system media controls and the tray icon.
//!
//! - Media keys and the "now playing" widgets of the desktop go through
//!   `mpris` on Linux (KDE, GNOME, Noctalia, Waybar's `mpris` module,
//!   `playerctl`, …), the System Media Transport Controls on Windows and the
//!   Now Playing center on macOS.
//! - The tray icon is a `StatusNotifierItem` on Linux (KDE, Waybar, GNOME with
//!   the `AppIndicator` extension, …), a notification-area icon on Windows and
//!   a status item in the menu bar on macOS.
//!
//! Everything reports back as [`SysEvent`]s, which the app polls once per
//! frame; the senders wake the UI so it also reacts while hidden.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use crate::config::RepeatMode;
use crate::desktop::ICON_PNG;

#[derive(Debug, Clone, PartialEq)]
pub enum SysEvent {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    /// Likes the current song, or takes the like back.
    Like,
    /// Jump by this many seconds (negative = back).
    SeekBy(f64),
    SeekTo(f64),
    #[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "only MPRIS asks for it"))]
    SetVolume(f32),
    #[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "only MPRIS asks for it"))]
    SetShuffle(bool),
    #[cfg_attr(not(target_os = "linux"), allow(dead_code, reason = "only MPRIS asks for it"))]
    SetRepeat(RepeatMode),
    /// Bring the window back (from the tray or the desktop's "raise").
    Show,
    /// Tray icon clicked: show the window, or hide it when it is in front.
    ToggleWindow,
    Quit,
    /// There is no tray to show the icon in.
    #[cfg_attr(any(windows, target_os = "macos"), allow(dead_code, reason = "Windows and macOS always have a tray"))]
    NoTray,
}

/// What the desktop should display for the current track.
#[derive(Clone, PartialEq, Default)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_url: String,
    pub url: String,
    pub duration: f64,
}

/// What the desktop can set besides the playback.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Controls {
    /// From 0 to 1.
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

#[derive(Clone)]
struct Notifier {
    tx: Sender<SysEvent>,
}

impl Notifier {
    fn send(&self, event: SysEvent) {
        let _ = self.tx.send(event);
        crate::wake::wake();
    }
}

pub struct System {
    notifier: Notifier,
    rx: Receiver<SysEvent>,
    hwnd: Option<*mut std::ffi::c_void>,
    media: Option<media::Media>,
    /// The media controls are switched on (they may still wait for a window).
    want_media: bool,
    tray: Option<tray::Tray>,
    /// The tray icon is switched on (on macOS it waits for the first window).
    want_tray: bool,
    window_seen: bool,
    /// Last state pushed to the desktop, to resend it after (re)enabling.
    now: Option<NowPlaying>,
    playback: Option<(bool, f64)>,
    playback_at: Instant,
    controls: Option<Controls>,
    /// The desktop has asked for other controls and shows them already, whether the app follows or not.
    controls_asked: bool,
    like: Option<bool>,
    #[cfg(test)]
    pub announced: Vec<f64>,
    #[cfg(test)]
    pub likes: Vec<Option<bool>>,
}

impl System {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            notifier: Notifier { tx },
            rx,
            hwnd: None,
            media: None,
            want_media: false,
            tray: None,
            want_tray: false,
            window_seen: false,
            now: None,
            playback: None,
            playback_at: Instant::now(),
            controls: None,
            controls_asked: false,
            like: None,
            #[cfg(test)]
            announced: Vec::new(),
            #[cfg(test)]
            likes: Vec::new(),
        }
    }

    /// The window the desktop's media controls belong to (Windows needs one). Only the first
    /// counts: on Windows the window lives as long as the app.
    pub fn set_window(&mut self, cc: &eframe::CreationContext<'_>) {
        let first = !self.window_seen;
        self.window_seen = true;
        if first && self.want_tray && self.tray.is_none() {
            self.set_tray(true);
        }
        if self.hwnd.is_some() {
            return;
        }
        self.hwnd = window_handle(cc);
        #[cfg(windows)]
        if let Some(hwnd) = self.hwnd {
            crate::desktop::windows::set_window_icons(hwnd);
            // the controls could not start without a window: now they can
            if self.media.is_none() && self.want_media {
                self.set_media(true);
            }
        }
    }

    pub fn poll(&mut self) -> Vec<SysEvent> {
        let events: Vec<_> = self.rx.try_iter().collect();
        self.controls_asked |= events.iter().any(|e| matches!(e, SysEvent::SetVolume(_) | SysEvent::SetShuffle(_) | SysEvent::SetRepeat(_)));
        events
    }

    #[cfg(test)]
    pub fn ask(&self, event: SysEvent) {
        self.notifier.send(event);
    }

    #[cfg(test)]
    pub fn controls(&self) -> Option<Controls> {
        self.controls
    }

    pub fn tray_active(&self) -> bool {
        self.tray.is_some()
    }

    /// Turn the media keys / system media controls on or off.
    pub fn set_media(&mut self, on: bool) {
        self.want_media = on;
        if !on {
            self.media = None;
            return;
        }
        if self.media.is_some() {
            return;
        }
        // on Windows the controls need a window; without one they can't work
        #[cfg(windows)]
        if self.hwnd.is_none() {
            log::warn!("no window handle for the media controls");
            return;
        }
        let notifier = self.notifier.clone();
        let Some(controls) = media::Media::start(self.hwnd, move |event| notifier.send(event)) else { return };
        self.media = Some(controls);
        self.push_now();
        self.push_playback();
        self.push_controls();
    }

    /// Is the song somewhere else than the desktop believes (a restart, a stall while loading, another tempo)?
    pub fn drifted(&self, position: f64, is_at_own_tempo: bool) -> bool {
        let Some((playing, sent)) = self.playback else { return false };
        let expected = if playing { sent + self.playback_at.elapsed().as_secs_f64() } else { sent };
        (position - expected).abs() > if is_at_own_tempo { 1.5 } else { 0.3 }
    }

    /// Tells the last position to those too who only hear of jumps.
    pub fn announce_position(&mut self) {
        #[cfg(test)]
        self.announced.extend(self.playback.map(|(_, position)| position));
        if let Some(media) = self.media.as_mut() {
            media.announce_position();
        }
    }

    #[cfg(test)]
    pub fn playback(&self) -> Option<(bool, f64)> {
        self.playback
    }

    /// Show or remove the tray icon.
    pub fn set_tray(&mut self, on: bool) {
        self.want_tray = on;
        // the status item needs the running application, which the first window starts
        let wait = cfg!(target_os = "macos") && !self.window_seen;
        if !on {
            self.tray = None;
        } else if self.tray.is_none() && !wait {
            self.put_up_tray(tray::Tray::start(self.notifier.clone()));
        }
    }

    /// A new icon knows nothing yet.
    fn put_up_tray(&mut self, tray: Option<tray::Tray>) {
        self.tray = tray;
        self.push_like();
        if let (Some(tray), Some((playing, _))) = (&self.tray, self.playback) {
            tray.set_playing(playing);
        }
    }

    /// The track that is loaded (or `None` when nothing is).
    pub fn set_track(&mut self, now: Option<NowPlaying>) {
        if self.now == now {
            return;
        }
        self.now = now;
        self.push_now();
    }

    /// Playing/paused and the current position in seconds.
    pub fn set_playback(&mut self, playing: bool, position: f64) {
        self.playback = Some((playing, position));
        self.playback_at = Instant::now();
        self.push_playback();
        if let Some(tray) = &self.tray {
            tray.set_playing(playing);
        }
    }

    /// Whether the current song is liked, `None` without a song.
    pub fn set_like(&mut self, liked: Option<bool>) {
        if self.like == liked {
            return;
        }
        self.like = liked;
        #[cfg(test)]
        self.likes.push(liked);
        self.push_like();
    }

    fn push_like(&self) {
        if let Some(tray) = &self.tray {
            tray.set_like(self.like);
        }
    }

    /// Returns whether the desktop had to be told.
    pub fn set_controls(&mut self, controls: Controls) -> bool {
        if self.controls == Some(controls) && !self.controls_asked {
            return false;
        }
        self.controls = Some(controls);
        self.controls_asked = false;
        self.push_controls();
        true
    }

    fn push_now(&mut self) {
        let Some(media) = self.media.as_mut() else { return };
        media.set_track(self.now.clone());
    }

    fn push_playback(&mut self) {
        let Some(media) = self.media.as_mut() else { return };
        let (playing, position) = self.playback.unwrap_or_default();
        media.set_playback(self.now.is_some(), playing, position);
    }

    fn push_controls(&mut self) {
        if let (Some(media), Some(controls)) = (self.media.as_mut(), self.controls) {
            media.set_controls(controls);
        }
    }
}

/// The label of the tray's entry for the like, and whether it can be picked.
fn like_entry(liked: Option<bool>) -> (&'static str, bool) {
    (if liked == Some(true) { "Remove from liked songs" } else { "Like this song" }, liked.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tray_entry_says_what_it_would_do_and_rests_without_a_song() {
        assert_eq!(like_entry(None), ("Like this song", false));
        assert_eq!(like_entry(Some(false)), ("Like this song", true));
        assert_eq!(like_entry(Some(true)), ("Remove from liked songs", true));
    }

    #[test]
    fn the_tray_hears_of_the_like_only_when_it_changes() {
        let mut system = System::new();
        for liked in [None, Some(false), Some(false), Some(true), None, None] {
            system.set_like(liked);
        }
        assert_eq!(system.likes, [Some(false), Some(true), None]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_tray_switched_on_again_hears_what_is_playing_and_liked() {
        let mut system = System::new();
        system.set_playback(true, 3.0);
        system.set_like(Some(true));
        let (tray, mut told) = tray::Tray::unseen();
        system.put_up_tray(Some(tray));
        let told: Vec<_> = std::iter::from_fn(|| told.try_recv().ok()).collect();
        assert!(told.contains(&tray::Change::Playing(true)) && told.contains(&tray::Change::Liked(Some(true))), "{told:?}");
    }

    #[test]
    fn a_song_at_another_tempo_is_corrected_sooner() {
        let mut system = System::new();
        system.set_playback(false, 10.0);
        for (position, own_tempo, another) in [(10.2, false, false), (10.4, false, true), (11.4, false, true), (11.6, true, true)] {
            assert_eq!([true, false].map(|is_at_own_tempo| system.drifted(position, is_at_own_tempo)), [own_tempo, another], "{position}");
        }
    }

    #[test]
    fn a_wish_the_app_does_not_follow_is_answered() {
        let mut system = System::new();
        let controls = Controls { volume: 1.0, shuffle: false, repeat: RepeatMode::Off };
        assert!(system.set_controls(controls));
        assert!(!system.set_controls(controls));
        system.ask(SysEvent::SetShuffle(true));
        system.poll();
        assert!(system.set_controls(controls));
        assert!(!system.set_controls(controls));
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn non_empty(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

#[cfg(windows)]
pub fn window_handle(cc: &eframe::CreationContext<'_>) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

#[cfg(not(windows))]
pub fn window_handle(_cc: &eframe::CreationContext<'_>) -> Option<*mut std::ffi::c_void> {
    None
}

/// The app icon as RGBA pixels.
fn icon_rgba(size: u32) -> Option<(Vec<u8>, u32, u32)> {
    let image = image::load_from_memory(ICON_PNG).ok()?;
    let image = image.resize(size, size, image::imageops::FilterType::Lanczos3).to_rgba8();
    let (w, h) = image.dimensions();
    Some((image.into_raw(), w, h))
}

// ------------------------------------------------------------ Media controls

#[cfg(target_os = "linux")]
mod media {
    use super::{Controls, NowPlaying, SysEvent};

    pub struct Media(crate::mpris::Mpris);

    impl Media {
        pub fn start(_hwnd: Option<*mut std::ffi::c_void>, send: impl Fn(SysEvent) + Send + Sync + 'static) -> Option<Self> {
            crate::mpris::Mpris::start(send).map(Self)
        }

        pub fn set_track(&mut self, now: Option<NowPlaying>) {
            self.0.set_track(now);
        }

        pub fn set_playback(&mut self, _loaded: bool, playing: bool, position: f64) {
            self.0.set_playback(playing, position);
        }

        pub fn announce_position(&mut self) {
            self.0.announce_position();
        }

        pub fn set_controls(&mut self, controls: Controls) {
            self.0.set_controls(controls);
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
mod media {
    use std::time::Duration;

    use souvlaki::{MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig, SeekDirection};

    use super::{non_empty, Controls, NowPlaying, SysEvent};

    pub struct Media(MediaControls);

    impl Media {
        pub fn start(hwnd: Option<*mut std::ffi::c_void>, send: impl Fn(SysEvent) + Send + Sync + 'static) -> Option<Self> {
            let config = PlatformConfig { dbus_name: "oxytide", display_name: "Oxytide", hwnd };
            let mut controls = MediaControls::new(config).map_err(|e| log::warn!("media controls unavailable: {e:?}")).ok()?;
            controls
                .attach(move |event| {
                    let sys = match event {
                        MediaControlEvent::Play => SysEvent::Play,
                        MediaControlEvent::Pause => SysEvent::Pause,
                        MediaControlEvent::Toggle => SysEvent::Toggle,
                        MediaControlEvent::Next => SysEvent::Next,
                        MediaControlEvent::Previous => SysEvent::Previous,
                        MediaControlEvent::Stop => SysEvent::Stop,
                        MediaControlEvent::Seek(SeekDirection::Forward) => SysEvent::SeekBy(10.0),
                        MediaControlEvent::Seek(SeekDirection::Backward) => SysEvent::SeekBy(-10.0),
                        MediaControlEvent::SeekBy(SeekDirection::Forward, d) => SysEvent::SeekBy(d.as_secs_f64()),
                        MediaControlEvent::SeekBy(SeekDirection::Backward, d) => SysEvent::SeekBy(-d.as_secs_f64()),
                        MediaControlEvent::SetPosition(MediaPosition(d)) => SysEvent::SeekTo(d.as_secs_f64()),
                        MediaControlEvent::Raise => SysEvent::Show,
                        MediaControlEvent::Quit => SysEvent::Quit,
                        MediaControlEvent::SetVolume(_) | MediaControlEvent::OpenUri(_) => return,
                    };
                    send(sys);
                })
                .map_err(|e| log::warn!("media controls unavailable: {e:?}"))
                .ok()?;
            Some(Self(controls))
        }

        pub fn set_track(&mut self, now: Option<NowPlaying>) {
            let Some(now) = now else { return };
            let result = self.0.set_metadata(MediaMetadata {
                title: non_empty(&now.title),
                artist: non_empty(&now.artist),
                album: non_empty(&now.album),
                cover_url: non_empty(&now.cover_url),
                duration: (now.duration > 0.0).then(|| Duration::from_secs_f64(now.duration)),
            });
            if let Err(e) = result {
                log::debug!("media metadata failed: {e:?}");
            }
        }

        pub fn set_playback(&mut self, loaded: bool, playing: bool, position: f64) {
            let progress = Some(MediaPosition(Duration::from_secs_f64(position.max(0.0))));
            let playback = match (loaded, playing) {
                (false, _) => MediaPlayback::Stopped,
                (true, true) => MediaPlayback::Playing { progress },
                (true, false) => MediaPlayback::Paused { progress },
            };
            if let Err(e) = self.0.set_playback(playback) {
                log::debug!("media playback state failed: {e:?}");
            }
        }

        // `set_playback` has told these systems
        #[allow(clippy::unused_self, reason = "like on Linux")]
        pub fn announce_position(&mut self) {}

        // these systems have no such controls for an app
        #[allow(clippy::unused_self, reason = "like on Linux")]
        pub fn set_controls(&mut self, _controls: Controls) {}
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
mod media {
    use super::{Controls, NowPlaying, SysEvent};

    pub struct Media;

    impl Media {
        pub fn start(_hwnd: Option<*mut std::ffi::c_void>, _send: impl Fn(SysEvent) + Send + Sync + 'static) -> Option<Self> {
            None
        }

        pub fn set_track(&mut self, _now: Option<NowPlaying>) {}

        pub fn set_playback(&mut self, _loaded: bool, _playing: bool, _position: f64) {}

        pub fn announce_position(&mut self) {}

        pub fn set_controls(&mut self, _controls: Controls) {}
    }
}

// ------------------------------------------------------------------- Linux

#[cfg(target_os = "linux")]
mod tray {
    //! `StatusNotifierItem` over D-Bus (no GTK needed).

    use ksni::menu::{MenuItem, StandardItem};
    use ksni::TrayMethods;

    use super::{icon_rgba, like_entry, Notifier, SysEvent};

    struct Item {
        notifier: Notifier,
        playing: bool,
        liked: Option<bool>,
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "oxytide".into()
        }

        fn title(&self) -> String {
            "Oxytide".into()
        }

        fn category(&self) -> ksni::Category {
            ksni::Category::ApplicationStatus
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let Some((mut data, width, height)) = icon_rgba(64) else { return Vec::new() };
            // RGBA → ARGB32 (network byte order)
            for px in data.as_chunks_mut::<4>().0 {
                px.rotate_right(1);
            }
            vec![ksni::Icon { width: width as i32, height: height as i32, data }]
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip { title: "Oxytide".into(), ..Default::default() }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            self.notifier.send(SysEvent::ToggleWindow);
        }

        fn secondary_activate(&mut self, _x: i32, _y: i32) {
            self.notifier.send(SysEvent::Toggle);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            let entry = |label: &str, event: SysEvent| StandardItem {
                label: label.into(),
                activate: Box::new(move |this: &mut Self| this.notifier.send(event.clone())),
                ..Default::default()
            };
            let (like, can_like) = like_entry(self.liked);
            vec![
                entry("Show / hide window", SysEvent::ToggleWindow).into(),
                MenuItem::Separator,
                entry(if self.playing { "Pause" } else { "Play" }, SysEvent::Toggle).into(),
                entry("Next track", SysEvent::Next).into(),
                entry("Previous track", SysEvent::Previous).into(),
                StandardItem { enabled: can_like, ..entry(like, SysEvent::Like) }.into(),
                MenuItem::Separator,
                entry("Quit", SysEvent::Quit).into(),
            ]
        }
    }

    #[derive(Debug, PartialEq)]
    pub(super) enum Change {
        Playing(bool),
        Liked(Option<bool>),
    }

    /// The tray icon lives on its own thread with its own async runtime.
    pub struct Tray {
        changes: tokio::sync::mpsc::UnboundedSender<Change>,
        stop: Option<tokio::sync::oneshot::Sender<()>>,
    }

    impl Tray {
        pub fn start(notifier: Notifier) -> Option<Self> {
            let (changes_tx, mut changes_rx) = tokio::sync::mpsc::unbounded_channel::<Change>();
            let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
            let spawned = std::thread::Builder::new().name("oxytide-tray".into()).spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                runtime.block_on(async move {
                    let forced_xembed = cfg!(debug_assertions) && std::env::var_os("OXYTIDE_XEMBED").is_some();
                    let tray = Item { notifier: notifier.clone(), playing: false, liked: None };
                    let spawned = if forced_xembed { Err("XEmbed forced".to_string()) } else { tray.spawn().await.map_err(|e| e.to_string()) };
                    let handle = match spawned {
                        Ok(handle) => handle,
                        Err(e) => {
                            log::info!("no StatusNotifierItem host ({e}); trying the X11 tray");
                            let clicks = notifier.clone();
                            let xembed = icon_rgba(crate::xembed::ICON_SIZE).ok_or_else(|| "no icon".to_string()).and_then(|(rgba, _, _)| {
                                crate::xembed::XEmbedTray::start(&rgba, move |click| {
                                    clicks.send(match click {
                                        crate::xembed::Click::Window => SysEvent::ToggleWindow,
                                        crate::xembed::Click::PlayPause => SysEvent::Toggle,
                                    });
                                })
                            });
                            match xembed {
                                Ok(icon) => {
                                    log::info!("tray icon docked in the X11 system tray");
                                    // it stays docked until the tray is switched off
                                    let _ = (&mut stop_rx).await;
                                    drop(icon);
                                }
                                Err(e) => {
                                    log::warn!("tray icon unavailable: {e}");
                                    notifier.send(SysEvent::NoTray);
                                }
                            }
                            return;
                        }
                    };
                    loop {
                        tokio::select! {
                            _ = &mut stop_rx => break,
                            change = changes_rx.recv() => match change {
                                Some(change) => {
                                    handle.update(|t| match change {
                                        Change::Playing(playing) => t.playing = playing,
                                        Change::Liked(liked) => t.liked = liked,
                                    }).await;
                                }
                                None => break,
                            },
                        }
                    }
                    handle.shutdown().await;
                });
            });
            spawned.ok()?;
            Some(Self { changes: changes_tx, stop: Some(stop_tx) })
        }

        /// An icon that is not there, with what it is told.
        #[cfg(test)]
        pub(super) fn unseen() -> (Self, tokio::sync::mpsc::UnboundedReceiver<Change>) {
            let (changes, told) = tokio::sync::mpsc::unbounded_channel();
            (Self { changes, stop: None }, told)
        }

        pub fn set_playing(&self, playing: bool) {
            let _ = self.changes.send(Change::Playing(playing));
        }

        pub fn set_like(&self, liked: Option<bool>) {
            let _ = self.changes.send(Change::Liked(liked));
        }
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
        }
    }
}

// ------------------------------------------------------- Windows and macOS

#[cfg(any(windows, target_os = "macos"))]
mod tray {
    //! Notification-area icon (Windows) or menu bar status item (macOS). Created on the UI
    //! thread, whose message loop also delivers its events.

    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    use super::{icon_rgba, like_entry, Notifier, SysEvent};

    pub struct Tray {
        _icon: TrayIcon,
        toggle: MenuItem,
        like: MenuItem,
    }

    impl Tray {
        pub fn start(notifier: Notifier) -> Option<Self> {
            let menu = Menu::new();
            let show = MenuItem::new("Show / hide window", true, None);
            let toggle = MenuItem::new("Play", true, None);
            let next = MenuItem::new("Next track", true, None);
            let previous = MenuItem::new("Previous track", true, None);
            let (label, enabled) = like_entry(None);
            let like = MenuItem::new(label, enabled, None);
            let quit = MenuItem::new("Quit", true, None);
            menu.append_items(&[&show, &PredefinedMenuItem::separator(), &toggle, &next, &previous, &like, &PredefinedMenuItem::separator(), &quit])
                .ok()?;

            let actions = [
                (show.id().clone(), SysEvent::ToggleWindow),
                (toggle.id().clone(), SysEvent::Toggle),
                (next.id().clone(), SysEvent::Next),
                (previous.id().clone(), SysEvent::Previous),
                (like.id().clone(), SysEvent::Like),
                (quit.id().clone(), SysEvent::Quit),
            ];
            let menu_notifier = notifier.clone();
            MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
                if let Some((_, action)) = actions.iter().find(|(id, _)| *id == event.id) {
                    menu_notifier.send(action.clone());
                }
            }));
            // a status item in the macOS menu bar opens its menu on a click, like every other
            let menu_on_click = cfg!(target_os = "macos");
            if !menu_on_click {
                TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                        notifier.send(SysEvent::ToggleWindow);
                    }
                }));
            }

            let builder = TrayIconBuilder::new().with_menu(Box::new(menu)).with_menu_on_left_click(menu_on_click).with_tooltip("Oxytide");
            #[cfg(target_os = "macos")]
            let builder = {
                let (rgba, w, h) = template_rgba()?;
                builder.with_icon_templated(tray_icon::Icon::from_rgba(rgba, w, h).ok()?)
            };
            #[cfg(not(target_os = "macos"))]
            let builder = {
                let (rgba, w, h) = icon_rgba(32)?;
                builder.with_icon(tray_icon::Icon::from_rgba(rgba, w, h).ok()?)
            };
            let tray = builder
                .build()
                .map_err(|e| log::warn!("tray icon unavailable: {e}"))
                .ok()?;
            Some(Self { _icon: tray, toggle, like })
        }

        pub fn set_playing(&self, playing: bool) {
            self.toggle.set_text(if playing { "Pause" } else { "Play" });
        }

        pub fn set_like(&self, liked: Option<bool>) {
            let (label, enabled) = like_entry(liked);
            self.like.set_text(label);
            self.like.set_enabled(enabled);
        }
    }

    /// The menu bar shows a template image: only its alpha counts, and macOS colours it to suit
    /// the bar. The light mark of the icon becomes the shape; its dark plate disappears.
    #[cfg(target_os = "macos")]
    fn template_rgba() -> Option<(Vec<u8>, u32, u32)> {
        let (mut rgba, w, h) = icon_rgba(36)?;
        for px in rgba.as_chunks_mut::<4>().0 {
            let light = px[..3].iter().map(|&c| u32::from(c)).min().unwrap_or(0);
            let alpha = light * u32::from(px[3]) / 255;
            *px = [0, 0, 0, alpha as u8];
        }
        Some((rgba, w, h))
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
mod tray {
    use super::Notifier;

    pub struct Tray;

    impl Tray {
        pub fn start(_notifier: Notifier) -> Option<Self> {
            None
        }

        pub fn set_playing(&self, _playing: bool) {}

        pub fn set_like(&self, _liked: Option<bool>) {}
    }
}
