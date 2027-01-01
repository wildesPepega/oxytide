//! The whole app for tests, drawn without a window. Nobody listens to its channels, and nothing of
//! the person who runs the tests is read or written.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Event, Modifiers, PointerButton, Pos2, Rect, Shape, Vec2};
use tokio::sync::mpsc::Receiver;

use super::theme_folder::Themes;
use super::{App, OpenPlaylist, Parts, User};
use crate::audio::Audio;
use crate::config::Settings;
use crate::discord::Discord;
use crate::download::Downloads;
use crate::eq::EqShared;
use crate::model::{Playlist, Track};
use crate::net::{Cmd, Ev, Net};
use crate::overlay::Overlay;
use crate::scrobble::Scrobbler;
use crate::theme::files::tests::Folder;
use crate::theme::files::{Found, Watch};
use crate::theme::fonts::{are_of_a_theme, Family, FontChoice, Fonts};
use crate::theme::popup_look;
use crate::theme::read::Design;

thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
    static FREED: Cell<usize> = const { Cell::new(0) };
}

/// How often this thread has asked for memory.
pub fn allocations() -> usize {
    ALLOCATIONS.get()
}

/// How often it has given some back.
pub fn freed() -> usize {
    FREED.get()
}

struct Counting;

#[global_allocator]
static COUNTING: Counting = Counting;

// SAFETY: the system's allocator does it all. The counters are plain numbers that need neither memory
// nor a destructor, so they can be used at any time in the life of a thread.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.set(ALLOCATIONS.get() + 1);
        // SAFETY: as the caller promises
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        FREED.set(FREED.get() + 1);
        // SAFETY: as the caller promises
        unsafe { System.dealloc(at, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.set(ALLOCATIONS.get() + 1);
        // SAFETY: as the caller promises
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: as the caller promises
        unsafe { System.realloc(at, layout, size) }
    }
}

pub struct TestApp {
    pub app: App,
    /// What the app asked of the network.
    pub commands: Receiver<Cmd>,
    /// What the network answers.
    pub events: std::sync::mpsc::Sender<Ev>,
    pub ctx: egui::Context,
    pub window: Vec2,
    pub pixels_per_point: f32,
    /// What the graphics card can do.
    pub texture_side: usize,
    /// Told to egui when it is another one, like at the start of the app.
    told_side: usize,
    /// What the desktop says about the window.
    pub viewport: egui::ViewportInfo,
    time: f64,
    /// The seconds from one frame to the next.
    pub step: f64,
    /// The app waits between two frames as it does in a window.
    pub is_live: bool,
    /// egui throws the first pass of each frame away.
    pub discards: bool,
    /// The keys that are held down.
    pub modifiers: Modifiers,
    /// What the app has put on the clipboard.
    pub copied: Vec<String>,
    /// Far enough ahead that nothing the app does by itself comes later.
    looked: Instant,
    /// They go away with the app.
    _folders: [Folder; 2],
    /// Kept as long as the app, or a font that is picked a second time would not be there.
    font_folder: Option<Folder>,
}

impl TestApp {
    /// The songs asked for, with whether the user has claimed the right to stream with that, and the claims without
    /// a song. All commands are gone afterwards.
    pub fn claims(&mut self) -> (Vec<(u64, bool)>, usize) {
        let (mut songs, mut claims, mut is_claimed) = (Vec::new(), 0, false);
        while let Ok(cmd) = self.commands.try_recv() {
            match cmd {
                Cmd::ResolveTrack { track_id, preload, by_hand, .. } => {
                    assert_eq!(by_hand, is_claimed && !preload, "{track_id}");
                    songs.push((track_id, by_hand));
                    claims -= usize::from(by_hand);
                }
                Cmd::Claim => claims += 1,
                _ => {}
            }
            is_claimed = matches!(cmd, Cmd::Claim);
        }
        (songs, claims)
    }

    /// Signed in, with two playlists, in the middle of the second of four songs.
    pub fn new(window: Vec2) -> Self {
        // Most tests are about Glass.
        let theme = crate::theme::files::GLASS.into();
        let cfg = Settings { check_updates: false, discord: false, media_keys: false, theme, ..Settings::default() };
        let (net, commands, events) = Net::silent();
        static APPS: AtomicUsize = AtomicUsize::new(0);
        let number = APPS.fetch_add(1, Ordering::Relaxed);
        let folder = |what: &str| Folder(std::env::temp_dir().join(format!("oxytide-{what}-{}-{number}", std::process::id())));
        let [downloads, overlay] = ["downloads", "overlay"].map(folder);
        let parts = Parts {
            net,
            audio: Audio::silent(),
            eq_shared: EqShared::new(cfg.eq.clone()),
            discord: Discord::silent(),
            scrobbler: Scrobbler::silent(),
            downloads: Downloads::new(Some(downloads.0.clone())),
            link_rx: std::sync::mpsc::channel().1,
            themes: Themes::new(std::env::temp_dir().join("oxytide-no-themes")),
            overlay: Overlay::new(overlay.0.clone()),
        };
        let user = User { name: "Alex".into(), country: "US".into() };
        let mut app = App::from_parts(cfg, Some(user), parts);
        // Not December: the settings button would move for some seconds after the start.
        app.today = || (2026, 6);
        app.playlists_loading = false;
        app.playlists = ["Morning", "Evening"].map(|title| Playlist { uuid: title.into(), title: title.into(), ..Default::default() }).into();
        app.queue = (1..=4).map(song).collect();
        (app.queue_index, app.cfg.last_index) = (1, 1);
        app.current = Some(song(2));
        app.playing = true;
        app.duration = 200.0;
        app.position = 100.0;

        let ctx = egui::Context::default();
        crate::ui::apply_theme(&ctx);
        app.egui_ctx = Some(ctx.clone());
        Self {
            app,
            commands,
            events,
            ctx,
            window,
            pixels_per_point: 1.0,
            texture_side: 2048,
            told_side: 0,
            viewport: egui::ViewportInfo::default(),
            time: 0.0,
            step: 0.1,
            is_live: false,
            discards: false,
            modifiers: Modifiers::NONE,
            copied: Vec::new(),
            looked: Instant::now() + Duration::from_secs(3600),
            _folders: [downloads, overlay],
            font_folder: None,
        }
    }

    /// Shows a playlist with the songs up to `count`.
    pub fn open_songs(&mut self, count: u64) {
        self.app.open_playlist = Some(OpenPlaylist {
            uuid: "Morning".into(),
            title: "Morning".into(),
            creator: String::new(),
            creator_id: None,
            description: String::new(),
            cover: None,
            tracks: Arc::new((1..=count).map(song).collect()),
            loading: false,
        });
    }

    /// Those of the open playlist.
    pub fn songs(&mut self) -> &mut Vec<Track> {
        Arc::make_mut(&mut self.app.open_playlist.as_mut().unwrap().tracks)
    }

    /// Into the tray and back, with a new window whose clock starts anew.
    pub fn reopen(&mut self, meanwhile: impl FnOnce(&mut Self)) {
        self.app.closing_to_tray = true;
        self.app.detach();
        meanwhile(self);
        self.ctx = egui::Context::default();
        (self.time, self.told_side) = (0.0, 0);
        self.app.attach(&eframe::CreationContext::_new_kittest(self.ctx.clone()));
    }

    /// Picks a design as if it came from the themes folder.
    pub fn pick(&mut self, design: Design) {
        self.app.themes.found = vec![("test".into(), Found::Design(Arc::new(design)))];
        self.app.cfg.theme = "test".into();
    }

    /// Draws until the fonts of the picked design are in use.
    #[track_caller]
    pub fn wait_for_fonts(&mut self) {
        let start = Instant::now();
        self.frame(vec![]);
        while self.app.fonts.are_loading() {
            assert!(start.elapsed() < Duration::from_secs(60), "the fonts are still not there");
            std::thread::sleep(Duration::from_millis(1));
            self.frame(vec![]);
        }
        self.frame(vec![]);
    }

    /// With `font` for all texts of the design in use.
    #[track_caller]
    pub fn in_font(mut self, font: Vec<u8>) -> Self {
        static FOLDERS: AtomicUsize = AtomicUsize::new(0);
        let folder = Folder::new(&format!("in-font-{}", FOLDERS.fetch_add(1, Ordering::Relaxed)), &[("a.ttf", font)]);
        self.app.themes.dir = folder.0.clone();
        self.font_folder = Some(folder);
        let choice = FontChoice { family: Family::File("a.ttf".into()), ..Default::default() };
        let fonts = Fonts { text: choice.clone(), strong: choice.clone(), display: choice, versions: Vec::new() };
        // The app follows what was picked only now.
        self.frame(vec![]);
        self.pick(Design { fonts, ..Design::clone(&self.app.design) });
        self.wait_for_fonts();
        assert!(are_of_a_theme(&self.ctx.fonts(|fonts| fonts.lock().fonts.definitions().clone())));
        self
    }

    /// Draws until the themes folder has answered.
    #[track_caller]
    pub fn wait_for_themes(&mut self) -> Drawn {
        let start = Instant::now();
        let mut drawn = self.frame(vec![]);
        while self.app.themes.is_waiting() {
            assert!(start.elapsed() < Duration::from_secs(60), "the themes folder still does not answer");
            std::thread::sleep(Duration::from_millis(1));
            drawn = self.frame(vec![]);
        }
        drawn
    }

    /// The app has looked at the theme in use as often as in this many seconds.
    #[track_caller]
    pub fn after_seconds(&mut self, seconds: u32) -> Drawn {
        self.wait_for_themes();
        for _ in 0..seconds {
            self.looked += Watch::EVERY;
            self.app.themes.look_at(self.looked);
            self.wait_for_themes();
        }
        self.frame(vec![])
    }

    /// One frame, one step after the last one.
    pub fn frame(&mut self, events: Vec<Event>) -> Drawn {
        self.time += self.step;
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, self.window));
        let max_texture_side = (std::mem::replace(&mut self.told_side, self.texture_side) != self.texture_side).then_some(self.texture_side);
        let mut input = egui::RawInput { screen_rect, max_texture_side, events, time: Some(self.time), focused: self.viewport.focused != Some(false), ..Default::default() };
        input.modifiers = self.modifiers;
        let viewport = egui::ViewportInfo { native_pixels_per_point: Some(self.pixels_per_point), ..self.viewport.clone() };
        input.viewports.insert(input.viewport_id, viewport);
        // On Wayland, the app would sleep until a screen is ready for the next frame.
        if !self.is_live {
            self.app.frame_at = Instant::now() - Duration::from_secs(1);
        }
        eframe::App::raw_input_hook(&mut self.app, &self.ctx, &mut input);
        let output = self.ctx.run(input, |ctx| {
            eframe::App::update(&mut self.app, ctx, &mut eframe::Frame::_new_kittest());
            if self.discards && ctx.output(|output| output.num_completed_passes) == 0 {
                ctx.request_discard("a test");
            }
        });
        for command in &output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                self.copied.push(text.clone());
            }
        }
        let sent = output.textures_delta.set.iter().map(|(_, delta)| &delta.image).filter(|image| matches!(image, egui::ImageData::Font(_)));
        Drawn {
            window: self.window,
            font_images: sent.map(|image| image.size()).collect(),
            shapes: output.shapes,
            repaint: output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            events: output.platform_output.events,
            cursor: output.platform_output.cursor_icon,
            commands: output.platform_output.commands,
        }
    }

    pub fn click(&mut self, pos: Pos2) -> Drawn {
        self.press(pos, PointerButton::Primary)
    }

    /// Goes there, presses, lets go and shows what came of it.
    pub fn press(&mut self, pos: Pos2, button: PointerButton) -> Drawn {
        let event = |pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
        for event in [Event::PointerMoved(pos), event(true), event(false)] {
            self.frame(vec![event]);
        }
        self.frame(vec![])
    }
}

/// Song `id` of an album and an artist of its own.
pub fn song(id: u64) -> Track {
    let track = serde_json::json!({
        "id": id,
        "title": format!("Song {id}"),
        "duration": 200,
        "artist": {"id": 10 + id, "name": format!("Artist {id}")},
        "album": {"id": 20 + id, "title": format!("Album {id}"), "cover": format!("cover-{id}")},
    });
    serde_json::from_value(track).unwrap()
}

/// What a frame has painted.
pub struct Drawn {
    pub window: Vec2,
    pub shapes: Vec<egui::epaint::ClippedShape>,
    /// Width and height of what the graphics card gets of the font texture, of all passes.
    pub font_images: Vec<[usize; 2]>,
    /// How soon the app wants to draw again.
    pub repaint: Duration,
    /// What a screen reader is told.
    pub events: Vec<egui::output::OutputEvent>,
    pub cursor: egui::CursorIcon,
    pub commands: Vec<egui::OutputCommand>,
}

impl Drawn {
    /// Where exactly `text` can be seen, in the order it was painted.
    pub fn texts(&self, text: &str) -> Vec<Rect> {
        self.find(|painted| painted == text)
    }

    /// The same for every text with `part` in it.
    pub fn containing(&self, part: &str) -> Vec<Rect> {
        self.find(|painted| painted.contains(part))
    }

    pub fn contains(&self, text: &str) -> bool {
        !self.containing(text).is_empty()
    }

    /// Whether the pill behind `label` carries the mark, which is the accent colour.
    #[track_caller]
    pub fn is_marked(&self, label: &str) -> bool {
        let name = *self.texts(label).first().unwrap_or_else(|| panic!("there is no \"{label}\""));
        let accent = popup_look().accent;
        self.shapes.iter().any(|clipped| matches!(&clipped.shape, Shape::Rect(pill) if pill.fill == accent && pill.rect.height() == 24.0 && pill.rect.contains_rect(name)))
    }

    fn find(&self, wanted: impl Fn(&str) -> bool) -> Vec<Rect> {
        fn collect(shape: &Shape, clip: Rect, wanted: &dyn Fn(&str) -> bool, found: &mut Vec<Rect>) {
            match shape {
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, clip, wanted, found)),
                Shape::Text(shape) if wanted(shape.galley.text()) => {
                    let rect = shape.visual_bounding_rect();
                    if clip.contains(rect.center()) {
                        found.push(rect);
                    }
                }
                _ => {}
            }
        }
        let mut found = Vec::new();
        self.shapes.iter().for_each(|clipped| collect(&clipped.shape, clipped.clip_rect, &wanted, &mut found));
        found
    }
}

mod tests {
    use super::*;
    use crate::download::store::Collection;

    #[test]
    fn a_frame_shows_the_song_and_asks_for_its_cover() {
        let mut test = TestApp::new(egui::vec2(1080.0, 720.0));
        let drawn = test.frame(vec![]);
        assert_eq!(drawn.texts("Song 2").len(), 1);
        let cover = test.app.current.as_ref().unwrap().cover_url(320).unwrap();
        let mut asked = std::iter::from_fn(|| test.commands.try_recv().ok());
        assert!(asked.any(|cmd| matches!(cmd, Cmd::Image(url) if url == cover)));
    }

    #[test]
    fn what_one_test_downloads_is_not_there_in_another() {
        let [mut one, mut other] = [(); 2].map(|()| TestApp::new(egui::vec2(1080.0, 720.0)));
        one.app.downloads.sign_in(1);
        one.app.downloads.keep(Collection { kind: "playlist".into(), id: "kept".into(), title: "Kept".into(), cover: None, tracks: vec![song(5)] });
        other.app.downloads.sign_in(1);
        assert!(other.app.downloads.signed_in() && other.app.downloads.progress("playlist", "kept").is_none());
        let folder = one.app.downloads.dir().to_owned();
        assert!(folder.exists());
        drop(one);
        assert!(!folder.exists());
    }

    #[test]
    fn tests_have_no_cache() {
        assert_eq!(crate::cache::dir(), None);
        assert_eq!(crate::net::cache_dir(), None);
    }
}
