//! Draws the whole app in colours of a file and looks at every letter: what does it lie on, and can
//! it be read there?

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use eframe::egui::epaint::ColorMode;
use eframe::egui::{pos2, vec2, Color32, Event, Id, Mesh, PointerButton, Pos2, Rect, Shape, Stroke, TextureId, Vec2};

use super::super::test_app::{song, Drawn, TestApp};
use super::super::{DeviceCode, Dialog, ImportItem, ImportState, NowTab, SettingsTab, Songs, View as Page, LIKED_UUID};
use super::tests::flood;
use super::{Drawer, WallKind};
use crate::config::RepeatMode;
use crate::jam::seal::SenderId;
use crate::model::{ActivityMonth, ArtistPage, CreditGroup, ImportTrack, Lyrics, Rewind, SearchResults};
use crate::theme::color::tests::beside;
use crate::theme::color::{contrast, ends_between, CoverColors, Duo, COMPARED, DEFAULT_PALETTE};
use crate::theme::parts::Role;
use crate::theme::read::{glass, read, Background, Design};
use crate::theme::{file_look, look, mirror, window_ground, Ground, Look, Song};
use crate::timeline::{Level, Wish};
use crate::ui::icons;

const WINDOW: Vec2 = vec2(1440.0, 900.0);
const PAPER: &str = "dark = \"#f4efe6\"\nlight = \"#1b1a18\"\n";
const BLUES: [Color32; 3] = [Color32::from_rgb(60, 90, 185), Color32::from_rgb(100, 80, 185), Color32::from_rgb(185, 120, 40)];
const ENDS: [Color32; 2] = [Color32::from_rgb(12, 14, 30), Color32::from_rgb(190, 150, 90)];
/// [`READABLE`](crate::theme::color::READABLE) less what rounding to 8 bits can take away.
const READABLE_AS_PAINTED: f32 = 4.4;

/// Glass's drawings in the colours of a duo.
fn duo(colors: &str, background: Background) -> Design {
    let text = format!("format = 2\nname = \"Test\"\n[colors]\nrecipe = \"duo\"\n{colors}");
    let mut design = read(&text).unwrap_or_else(|problem| panic!("{problem}\n{text}"));
    design.main.background = background;
    design.detail.background = background;
    design
}

/// The song's cover has these colours, and they have arrived in the window.
fn with_cover(design: Design, palette: [Color32; 3]) -> TestApp {
    let mut test = TestApp::new(WINDOW);
    cover_arrives(&mut test, palette);
    test.pick(design);
    settle(&mut test);
    test
}

pub fn cover_arrives(test: &mut TestApp, palette: [Color32; 3]) {
    let cover = test.app.current.as_ref().unwrap().cover_url(320).unwrap();
    test.app.cover_colors.insert(cover, CoverColors { palette, ends: ends_between(ENDS) }, 1);
}

fn settle(test: &mut TestApp) -> Drawn {
    for _ in 0..30 {
        test.frame(vec![]);
    }
    test.frame(vec![])
}

fn colours(test: &mut TestApp) -> Duo {
    settle(test);
    file_look().duo.expect("the look of a duo")
}

fn hsl(color: Color32) -> (f32, f32, f32) {
    crate::theme::color::to_hsl(color)
}

#[test]
fn a_grey_cover_uses_the_files_colours() {
    let file = "dark = \"#101820\"\nmid = \"#406080\"\nlight = \"#a0d0ff\"\n";
    let own = Duo { dark: Color32::from_rgb(0x10, 0x18, 0x20), mid: Color32::from_rgb(0x40, 0x60, 0x80), light: Color32::from_rgb(0xa0, 0xd0, 0xff) };
    let mut test = with_cover(duo(file, Background::Cover), DEFAULT_PALETTE);
    assert_eq!(colours(&mut test), own);

    let mut test = with_cover(duo(file, Background::Cover), BLUES);
    assert_eq!(colours(&mut test), crate::theme::color::duo_for(BLUES).unwrap());
    test.app.current = None;
    assert_eq!(colours(&mut test), own, "without a song");

    let mut test = with_cover(duo(&format!("source = \"fixed\"\n{file}"), Background::Cover), BLUES);
    assert_eq!(colours(&mut test), own);
}

#[test]
fn matching_the_cover_can_be_switched_off() {
    let mut test = with_cover(duo(PAPER, Background::Cover), BLUES);
    let of_the_cover = colours(&mut test);
    test.app.cfg.theme_from_cover = false;
    let own = colours(&mut test);
    assert_eq!((own.dark, own.light), (Color32::from_rgb(0xf4, 0xef, 0xe6), Color32::from_rgb(0x1b, 0x1a, 0x18)));
    test.app.cfg.theme_from_cover = true;
    assert_eq!(colours(&mut test), of_the_cover);
}

#[test]
fn a_light_theme_stays_light() {
    let mut test = with_cover(duo(PAPER, Background::Cover), BLUES);
    let own = colours(&mut test);
    assert!(hsl(own.dark).2 > 0.5 && hsl(own.light).2 < 0.2, "{own:?}");
    assert!(contrast(own.dark, own.light) >= 7.0);
    let mut test = with_cover(duo("", Background::Cover), BLUES);
    let own = colours(&mut test);
    assert!(hsl(own.dark).2 < 0.2 && hsl(own.light).2 > 0.5, "{own:?}");
}

#[test]
fn the_three_colours_glide_to_the_next_song() {
    let mut test = with_cover(duo("", Background::Cover), BLUES);
    let before = colours(&mut test);
    test.app.current = Some(song(3));
    cover_arrives(&mut test, [Color32::from_rgb(185, 60, 60), Color32::from_rgb(60, 185, 100), Color32::from_rgb(60, 90, 185)]);
    let mut seen = vec![];
    for _ in 0..40 {
        test.frame(vec![]);
        seen.push(file_look().duo.unwrap());
    }
    let after = *seen.last().unwrap();
    assert_ne!(after, before);
    let between = seen.iter().filter(|duo| **duo != before && **duo != after).count();
    assert!(between > 5, "{between} steps");
}

#[test]
fn a_theme_with_a_duo_starts_in_its_own_colours() {
    let mut test = TestApp::new(WINDOW);
    test.pick(duo(PAPER, Background::Cover));
    test.frame(vec![]);
    assert_eq!(file_look().duo.unwrap().dark, Color32::from_rgb(0xf4, 0xef, 0xe6), "no flash of another colour");
}

#[test]
fn glass_looks_the_same_after_a_duo() {
    let mut test = with_cover(duo(PAPER, Background::Cover), BLUES);
    test.app.cfg.theme = crate::theme::files::GLASS.into();
    settle(&mut test);
    let after = (look(), test.ctx.style().visuals.clone());
    let mut fresh = with_cover(Design::clone(glass()), BLUES);
    settle(&mut fresh);
    assert_eq!(after, (look(), fresh.ctx.style().visuals.clone()));
}

/// Everything painted, in order, with what it is clipped to.
fn flat(drawn: &Drawn) -> Vec<(Rect, &Shape)> {
    fn add<'a>(clip: Rect, shape: &'a Shape, all: &mut Vec<(Rect, &'a Shape)>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| add(clip, shape, all)),
            _ => all.push((clip, shape)),
        }
    }
    let mut all = vec![];
    drawn.shapes.iter().for_each(|clipped| add(clipped.clip_rect, &clipped.shape, &mut all));
    all
}

/// The colour of a mesh at a point, or `Err` if it is a picture.
fn mesh_at(mesh: &Mesh, at: Pos2) -> Result<Option<Color32>, ()> {
    if !mesh.calc_bounds().contains(at) {
        return Ok(None);
    }
    for corners in mesh.indices.chunks(3) {
        let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[corners[i] as usize]);
        let cross = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        let area = cross(a.pos, b.pos, c.pos);
        let shares = [cross(b.pos, c.pos, at), cross(c.pos, a.pos, at), cross(a.pos, b.pos, at)].map(|part| part / area);
        if area != 0.0 && shares.iter().all(|share| *share >= -1e-4) {
            if mesh.texture_id != TextureId::default() {
                return Err(());
            }
            let channel = |i: usize| (0..3).map(|k| shares[k] * f32::from([a, b, c][k].color[i])).sum::<f32>().round() as u8;
            return Ok(Some(Color32::from_rgba_premultiplied(channel(0), channel(1), channel(2), channel(3))));
        }
    }
    Ok(None)
}

/// What is painted below a point, or `None` where that is a picture.
fn ground_at(below: &[(Rect, &Shape)], at: Pos2) -> Option<Color32> {
    let mut ground = Some(Color32::BLACK);
    for (clip, shape) in below.iter().filter(|(clip, _)| clip.contains(at)) {
        let fill = match shape {
            Shape::Rect(shape) if shape.rect.intersect(*clip).contains(at) && shape.blur_width == 0.0 => {
                if shape.brush.is_some() { Err(()) } else { Ok(Some(shape.fill)) }
            }
            Shape::Circle(shape) if shape.center.distance(at) < shape.radius => Ok(Some(shape.fill)),
            Shape::Mesh(mesh) => mesh_at(mesh, at),
            _ => Ok(None),
        };
        ground = match fill {
            Err(()) => None,
            Ok(Some(fill)) if fill.is_opaque() => Some(fill),
            Ok(Some(fill)) => ground.map(|ground| ground.blend(fill)),
            Ok(None) => ground,
        };
    }
    ground
}

/// Every text that has less contrast to what it lies on.
fn unreadable(drawn: &Drawn, needed: f32) -> BTreeSet<String> {
    unreadable_but(drawn, needed, |_, _| false)
}

fn unreadable_but(drawn: &Drawn, needed: f32, is_exempt: impl Fn(&str, Pos2) -> bool) -> BTreeSet<String> {
    let all = flat(drawn);
    let mut found = BTreeSet::new();
    for (index, (clip, shape)) in all.iter().enumerate() {
        let Shape::Text(text) = shape else { continue };
        for row in &text.galley.rows {
            let mut last = None;
            for glyph in row.glyphs.iter().filter(|glyph| !glyph.chr.is_whitespace()) {
                if last.replace(glyph.section_index) == Some(glyph.section_index) {
                    continue;
                }
                let at = text.pos + glyph.logical_rect().center().to_vec2();
                if !clip.contains(at) {
                    continue;
                }
                let format = &text.galley.job.sections[glyph.section_index as usize].format;
                let color = text.override_text_color.unwrap_or(format.color);
                let color = if color == Color32::PLACEHOLDER { text.fallback_color } else { color };
                let color = color.gamma_multiply(text.opacity_factor);
                if color == Color32::TRANSPARENT {
                    continue;
                }
                let is_covered = all[index + 1..].iter().any(|(clip, shape)| clip.contains(at) && match shape {
                    Shape::Circle(over) => over.fill.is_opaque() && over.center.distance(at) < over.radius,
                    Shape::Rect(over) => over.fill.is_opaque() && over.rect.contains(at),
                    _ => false,
                });
                let Some(ground) = ground_at(&all[..index], at).filter(|_| !is_covered) else { continue };
                let ground = ground.blend(format.background);
                let contrast = contrast(ground.blend(color), ground);
                if contrast < needed && !is_exempt(text.galley.text(), at) {
                    found.insert(format!("{:?} at {at:?}: {:?} on {ground:?} is {contrast:.1}", text.galley.text(), ground.blend(color)));
                }
            }
        }
    }
    found
}

/// The app in one of its states.
type Scene = (&'static str, fn(&mut TestApp));

const SCENES: &[Scene] = &[
    ("home", |_| {}),
    ("songs", |test| test.open_songs(40)),
    ("library", |test| {
        test.app.cfg.sidebar_expanded = true;
        test.open_songs(3);
    }),
    ("queue", |test| test.app.queue_open = true),
    ("empty playlist", |test| test.open_songs(0)),
    ("search", |test| {
        test.app.view = Page::Search;
        test.app.search_query = "neon".into();
        test.app.last_query = "neon".into();
        test.app.results = Some(SearchResults { tracks: vec![song(2), song(8)], ..Default::default() });
    }),
    ("recent searches", |test| {
        test.app.cfg.recent_searches = vec!["neon".into(), "blue".into()];
        test.app.focus_search(&test.ctx);
    }),
    ("lyrics", |test| {
        test.app.now_open = true;
        settle(test);
        test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: "First line\nSecond line".into(), synced: vec![] });
    }),
    ("credits", |test| {
        test.app.now_open = true;
        test.app.now_tab = NowTab::Credits;
        settle(test);
        test.app.credits = Some(vec![CreditGroup { role: "Producer".into(), people: vec![("Ann".into(), Some(1)), ("Bo".into(), None)] }]);
    }),
    ("queue in the drawer", |test| in_drawer(test, Drawer::Queue)),
    ("lyrics in the drawer", |test| {
        in_drawer(test, Drawer::Text);
        test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: "First line\nSecond line".into(), synced: vec![] });
    }),
    ("credits in the drawer", |test| {
        in_drawer(test, Drawer::Credits);
        test.app.credits = Some(vec![CreditGroup { role: "Producer".into(), people: vec![("Ann".into(), Some(1)), ("Bo".into(), None)] }]);
    }),
    ("the wall", on_the_wall),
    ("more", |test| {
        // Only a window this small has the menu in every theme.
        test.window = vec2(300.0, 500.0);
        test.app.now_open = true;
        let more = settle(test).texts(crate::ui::icons::DOTS_THREE).last().map(|place| place.center());
        test.click(more.expect("the button"));
    }),
    ("rewind", |test| {
        let months = (1..=12).map(|month| ActivityMonth { year: 2026, month, title: "May".into(), streams: u64::from(month) * 40, artists: vec![(Default::default(), 9)] });
        test.app.view = Page::Rewind;
        test.app.rewind = Some(Rewind { year: 2026, years: vec![2026, 2025], months: months.collect(), playlists: vec![] });
    }),
    ("settings menu", |test| test.app.profile_menu_open = true),
    ("song menu", |test| {
        test.open_songs(5);
        let place = settle(test).texts("Song 4").last().unwrap().center();
        test.press(place, PointerButton::Secondary);
    }),
    ("offline and a toast", |test| {
        test.app.offline = true;
        test.app.toast = Some(("Playing next".into(), Instant::now() - Duration::from_secs(1)));
    }),
    ("a toast with a button", |test| {
        test.app.queue_remove(2);
        test.app.toast.as_mut().unwrap().1 -= Duration::from_secs(1);
    }),
    ("an error", |test| test.app.toast = Some(("Could not load it".into(), Instant::now() - Duration::from_secs(1)))),
    ("add to playlist", |test| {
        test.open_songs(5);
        let place = settle(test).texts("Song 4").last().unwrap().center();
        test.press(place, PointerButton::Secondary);
        let entry = settle(test).containing("Add to playlist").last().unwrap().center();
        test.click(entry);
    }),
    ("create", |test| test.app.dialog = Some(Dialog::Create { text: "Name".into() })),
    ("create with a song", |test| test.app.ask_for_new_playlist("Name".into(), Songs::These(vec![(&song(1)).into()]))),
    ("save queue", |test| test.app.dialog = Some(Dialog::SaveQueue { text: "Name".into() })),
    ("delete", |test| test.app.dialog = Some(Dialog::Delete { uuid: "Morning".into(), title: "Morning".into() })),
    ("edit", |test| {
        test.app.dialog = Some(Dialog::Edit { uuid: "Morning".into(), title: "Morning".into(), description: "Quiet".into(), cover: None, current: None, remove: true });
    }),
    ("join a jam", |test| test.app.dialog = Some(Dialog::JamJoin { code: "K7QM-4XRT-9HCB-2WPN".into(), server: String::new(), error: Some("No jam has this code".into()) })),
    ("start a jam", |test| test.app.dialog = Some(Dialog::JamStart { name: "Alex".into(), server: String::new(), direct: true })),
    ("kick", |test| test.app.dialog = Some(Dialog::JamKick { sender: SenderId::default(), name: "Bo".into() })),
    ("playback", |test| settings(test, SettingsTab::Playback)),
    ("equalizer", |test| settings(test, SettingsTab::Equalizer)),
    ("equalizer on", |test| {
        test.app.cfg.eq.enabled = true;
        settings(test, SettingsTab::Equalizer);
    }),
    ("downloads", |test| settings(test, SettingsTab::Downloads)),
    ("appearance", |test| settings(test, SettingsTab::Appearance)),
    ("discord", |test| settings(test, SettingsTab::Discord)),
    ("jam", |test| settings(test, SettingsTab::Jam)),
    ("scrobbling", |test| settings(test, SettingsTab::Scrobbling)),
    ("overlay", |test| settings(test, SettingsTab::Overlay)),
    ("system", |test| {
        let notes = "## New\n- **Ink** and `code`, a [link](https://example.com)\n\n> Quote\n\n```\noxytide --version\n```\n\n| A | B |\n|---|---|\n| 1 | 2 |\n";
        test.app.update.available = Some(crate::update::Release { version: "9.9.9".into(), notes: notes.into(), page: "https://example.com".into(), asset: None });
        settings(test, SettingsTab::System);
    }),
    ("shortcuts", |test| settings(test, SettingsTab::Shortcuts)),
    ("account", |test| settings(test, SettingsTab::Account)),
    ("sign in", |test| test.app.user = None),
    ("signing in", |test| {
        test.app.user = None;
        test.app.login_busy = true;
    }),
    ("sign-in code", |test| {
        test.app.user = None;
        test.app.device_code = Some(DeviceCode { user_code: "ABCDE".into(), uri: "https://link.tidal.com/ABCDE".into(), uri_complete: None });
    }),
];

fn in_drawer(test: &mut TestApp, what: Drawer) {
    test.app.open_drawer(what);
    settle(test);
}

fn settings(test: &mut TestApp, tab: SettingsTab) {
    test.app.settings_open = true;
    test.app.settings_tab = tab;
}

/// Light, dark, coloured, and files that nobody would write.
fn themes() -> Vec<(&'static str, Design)> {
    let color = |text: &str| Background::Color(crate::theme::parts::ColorRef { base: crate::theme::parts::ColorName::Hex(crate::theme::old::parse_hex(text).unwrap()), opacity: 1.0 });
    let role = |role| Background::Color(crate::theme::parts::ColorRef { base: crate::theme::parts::ColorName::Role(role), opacity: 1.0 });
    let fixed = |more: &str| format!("source = \"fixed\"\n{more}");
    let panels = |dark: &str, light: &str, fill: &str| {
        duo(&fixed(&format!("dark = \"{dark}\"\nlight = \"{light}\"\npanel = \"{fill}\"\npanel_clear = \"{fill}\"")), Background::Cover)
    };
    let glass = |panels: &str, window: &str| {
        let text = include_str!("../../theme/glass.toml").replace("\"panel\"", panels).replace("\"panel_clear\"", panels);
        read(&text.replace("background = \"cover\"", &format!("background = {window}"))).unwrap()
    };
    vec![
        ("Glass with white panels", glass("\"#fff\"", "\"cover\"")),
        ("Glass with thin white panels", glass("\"#fff 40%\"", "\"cover\"")),
        ("Glass on white", glass("\"panel_clear\"", "\"#fff\"")),
        ("Glass on grey", glass("\"card\"", "\"#888\"")),
        ("board", read(include_str!("../../../examples/themes/board.toml")).unwrap()),
        ("sidecar", read(include_str!("../../../examples/themes/sidecar.toml")).unwrap()),
        ("songbook", read(include_str!("../../../examples/themes/songbook.toml")).unwrap()),
        ("marquee", read(include_str!("../../../examples/themes/marquee.toml")).unwrap()),
        ("Flood", read(include_str!("../../theme/flood.toml")).unwrap()),
        ("paper", duo(&fixed(PAPER), role(Role::Background))),
        ("paper on a wallpaper", duo(&fixed(PAPER), Background::Fluid)),
        ("example", duo(&fixed("dark = \"#1b1030\"\nlight = \"#d9c8ff\""), role(Role::Background))),
        ("grey on grey", duo(&fixed("dark = \"#777\"\nlight = \"#808080\""), role(Role::Background))),
        ("white panels", duo(&fixed("dark = \"#1b1030\"\nlight = \"#d9c8ff\"\npanel = \"#fff\"\npanel_clear = \"#fff 80%\""), role(Role::Background))),
        ("white menus", duo(&fixed("dark = \"#1b1030\"\nlight = \"#d9c8ff\"\npanel_solid = \"#fff\""), Background::Cover)),
        ("every role the same", duo(&fixed("dark = \"#246\"\nlight = \"#246\"\ncard = \"light\"\ncard_hover = \"light\"\nglare = \"dark\"\naccent_dim = \"light\"\ncode_ground = \"light\""), color("#abc"))),
        ("thin white panels on a dark wallpaper", panels("#1b1030", "#d9c8ff", "#fff 30%")),
        ("white panels on a dark wallpaper", panels("#1b1030", "#d9c8ff", "#fff 40%")),
        ("grey panels on a dark wallpaper", panels("#1b1030", "#d9c8ff", "#888 80%")),
        ("thin black panels on a light wallpaper", panels("#f4efe6", "#1b1a18", "#000 40%")),
        ("black panels on a light wallpaper", panels("#f4efe6", "#1b1a18", "#000 50%")),
    ]
}

/// What can lie in the flood: everything but menus, dialogs, notes and the drawer.
const FLOODED: &[Scene] = &[
    ("home", |test| test.app.queue_open = true),
    ("a card under the pointer", |test| point_at(test, "Evening")),
    ("a button under the pointer", |test| point_at(test, "Refresh")),
    ("songs", |test| {
        test.open_songs(40);
        test.app.liked_ids.extend([2, 3]);
    }),
    ("a song under the pointer", |test| {
        test.open_songs(5);
        point_at(test, "Song 1");
    }),
    ("an artist under the pointer", |test| {
        test.open_songs(5);
        point_at(test, "Artist 1");
    }),
    ("songs offline", |test| {
        test.open_songs(5);
        test.app.offline = true;
    }),
    ("liked songs", |test| {
        test.open_songs(5);
        test.app.open_playlist.as_mut().unwrap().uuid = LIKED_UUID.into();
    }),
    ("filtered songs", |test| {
        test.open_songs(5);
        test.app.list_filter = "Song 4".into();
        settle(test);
        test.ctx.memory_mut(|memory| memory.request_focus(Id::new("list_filter")));
    }),
    ("empty playlist", |test| test.open_songs(0)),
    ("a playlist that loads", |test| {
        test.open_songs(0);
        test.app.open_playlist.as_mut().unwrap().loading = true;
    }),
    ("an empty search", |test| test.app.focus_search(&test.ctx)),
    ("search", |test| {
        test.app.view = Page::Search;
        test.app.search_query = "neon".into();
        test.app.last_query = "neon".into();
        let albums = vec![song(3).album.unwrap()];
        test.app.results = Some(SearchResults { tracks: vec![song(2), song(8)], albums, artists: song(4).artist_list(), playlists: test.app.playlists.clone() });
    }),
    ("artist", |test| {
        test.app.view = Page::Artist;
        test.app.current_artist = Some(7);
        let page = ArtistPage { top_tracks: (1..=4).map(song).collect(), albums: vec![song(3).album.unwrap()], ..Default::default() };
        test.app.artist_pages.insert(7, page, 1);
    }),
    ("import", |test| import(test, true)),
    ("an import that loads", |test| import(test, false)),
    ("rewind", |test| {
        rewind(test);
        test.app.rewind_month = Some(5);
        test.app.rewind_since = Instant::now() - Duration::from_secs(10);
    }),
    ("the rewind appears", rewind),
    ("a jam", |test| test.app.join_silent_jam()),
    ("news", |test| test.app.today = || (2026, 12)),
    ("nothing plays", |test| {
        test.app.current = None;
        test.app.queue.clear();
    }),
    ("every button is on", |test| {
        test.app.cfg.shuffle = true;
        test.app.cfg.repeat = RepeatMode::One;
        test.app.liked_ids.insert(2);
        test.app.cfg.volume = 0.0;
        point_at(test, icons::PAUSE);
    }),
    ("the wall", on_the_wall),
    ("the wall with only downloads", |test| {
        test.app.downloads.sign_in(1);
        test.app.library_downloads = true;
        on_the_wall(test);
    }),
    ("a tile under the pointer", |test| {
        on_the_wall(test);
        point_at(test, "Evening");
    }),
    ("a button of the wall under the pointer", |test| {
        on_the_wall(test);
        point_at(test, icons::ARROW_SQUARE_IN);
    }),
    ("an empty wall", |test| {
        test.app.playlists.clear();
        on_the_wall(test);
    }),
    ("a wall that loads", |test| {
        test.app.playlists.clear();
        test.app.playlists_loading = true;
        on_the_wall(test);
    }),
];

/// One playlist is open and another one plays.
fn on_the_wall(test: &mut TestApp) {
    test.open_songs(3);
    test.app.playing_from = Some("Evening".into());
    test.app.open_wall(WallKind::Playlists);
    settle(test);
}

fn point_at(test: &mut TestApp, text: &str) {
    let at = settle(test).texts(text).last().unwrap_or_else(|| panic!("there is no {text:?}")).center();
    test.frame(vec![Event::PointerMoved(at)]);
}

fn rewind(test: &mut TestApp) {
    let artists = |month| vec![(song(month).artist_list().remove(0), 9), (song(month + 1).artist_list().remove(0), 5)];
    let months = (1..=11).map(|month| ActivityMonth { year: 2026, month, title: "May".into(), streams: u64::from(month) * 40, artists: artists(u64::from(month)) });
    test.app.view = Page::Rewind;
    test.app.rewind = Some(Rewind { year: 2026, years: vec![2026, 2025], months: months.collect(), playlists: test.app.playlists.clone() });
    test.app.rewind_since = Instant::now();
}

fn import(test: &mut TestApp, is_loaded: bool) {
    let item = |id: u64, found: bool, sure: bool, checked: bool| ImportItem {
        src: ImportTrack { title: format!("Song {id}"), artists: "Artist".into(), duration: 200 },
        found: found.then(|| song(id)),
        sure,
        selected: sure,
        checked,
    };
    let items = [(true, true, true), (true, false, true), (false, false, true), (false, false, false)].iter().cycle().take(100).enumerate();
    let items = items.map(|(i, (found, sure, checked))| item(i as u64, *found, *sure, *checked)).collect();
    test.app.view = Page::Import;
    test.app.import = Some(ImportState { job: 1, cover: None, items, loaded: is_loaded, title: "Mix".into() });
}

/// The colours that a shape is painted in, but not the ones of a picture.
fn painted_colours(shape: &Shape) -> Vec<Color32> {
    let stroke = |stroke: &Stroke| if stroke.width > 0.0 { stroke.color } else { Color32::TRANSPARENT };
    match shape {
        Shape::Noop => vec![],
        Shape::Rect(shape) if shape.brush.is_some() => vec![],
        Shape::Rect(shape) => vec![shape.fill, stroke(&shape.stroke)],
        Shape::Circle(shape) => vec![shape.fill, stroke(&shape.stroke)],
        Shape::LineSegment { stroke: line, .. } => vec![stroke(line)],
        Shape::Path(path) => match path.stroke.color {
            ColorMode::Solid(color) if path.stroke.width > 0.0 => vec![path.fill, color],
            ColorMode::Solid(_) => vec![path.fill],
            ColorMode::UV(_) => panic!("a line in many colours"),
        },
        Shape::Mesh(mesh) if mesh.texture_id != TextureId::default() => vec![],
        Shape::Mesh(mesh) => mesh.vertices.iter().map(|corner| corner.color).collect(),
        Shape::Text(text) => {
            let own = |color: Color32| if color == Color32::PLACEHOLDER { text.fallback_color } else { text.override_text_color.unwrap_or(color) };
            let sections = text.galley.job.sections.iter().map(|section| &section.format);
            sections.flat_map(|format| [own(format.color), format.background, stroke(&format.underline)]).map(|color| color.gamma_multiply(text.opacity_factor)).collect()
        }
        // The flood: a shader paints it, over everything else.
        Shape::Callback(_) => Vec::new(),
        _ => panic!("{shape:?} is not looked at"),
    }
}

/// The tile of the liked songs is painted like a page could paint a gradient of its own.
fn is_liked_art(shape: &Shape) -> bool {
    matches!(shape, Shape::Mesh(mesh) if mesh.texture_id == TextureId::default() && mesh.vertices.len() == 37 && (mesh.calc_bounds().width() - mesh.calc_bounds().height()).abs() < 0.1)
}

#[test]
fn flood_draws_only_its_two_colours() {
    let mut wrong = BTreeSet::new();
    for window in [vec2(960.0, 600.0), vec2(1920.0, 1080.0)] {
        for palette in [DEFAULT_PALETTE, BLUES] {
            for (scene, set) in FLOODED {
                let mut test = flood(window);
                cover_arrives(&mut test, palette);
                settle(&mut test);
                set(&mut test);
                test.frame(vec![]);
                let drawn = test.frame(vec![]);
                let duo = file_look().duo.expect("the look of a duo").apart();
                let mut covers: Vec<Rect> = test.app.rects.places.iter().filter(|(name, _)| name == "cover" && test.app.wall.t < 1.0).map(|(_, cover)| *cover).collect();
                // It lies above the flood, so its text is made readable without staying on the line.
                let note: Vec<Rect> = drawn.texts("Offline · downloads play").iter().map(|note| note.expand2(vec2(40.0, 20.0))).collect();
                // Only the shadow of a tooltip, which is above the flood as well.
                let is_soft = |shape: &Shape| matches!(shape, Shape::Rect(shape) if shape.blur_width > 0.0);
                for (clip, shape) in flat(&drawn).into_iter().filter(|(_, shape)| !is_soft(shape)) {
                    let whole = shape.visual_bounding_rect();
                    let area = whole.intersect(clip);
                    if !area.is_positive() || covers.iter().any(|cover| cover.contains(area.center())) {
                        continue;
                    }
                    if is_liked_art(shape) {
                        covers.push(whole);
                        continue;
                    }
                    // What stands in for a picture is not one yet, but what lies on it is painted for one.
                    if matches!(shape, Shape::Rect(square) if square.rect.width() > 100.0 && square.rect.width() == square.rect.height()) {
                        covers.push(whole);
                    }
                    let is_note = note.iter().any(|note| note.contains(area.center()));
                    for color in painted_colours(shape) {
                        if is_note && color == look().text_dim {
                            continue;
                        }
                        let off = beside(duo, duo.dark.blend(color));
                        if off > 2.0 {
                            let what = if let Shape::Text(text) = shape { text.galley.text().to_owned() } else { format!("{area:?}") };
                            wrong.insert(format!("{scene} in {window:?}: {color:?} is {off:.0} beside the line, {what}"));
                        }
                    }
                }
                let mut faint = unreadable(&drawn, READABLE_AS_PAINTED);
                // The box of a song that was not found cannot be ticked.
                faint.retain(|text| !text.contains(&format!("{:?}", icons::SQUARE)));
                wrong.extend(report("flood", scene, &faint));
            }
        }
    }
    let wrong: Vec<_> = wrong.into_iter().collect();
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn the_pages_fit_beside_the_cover_of_flood() {
    let mut wrong = BTreeSet::new();
    for window in [vec2(960.0, 600.0), vec2(1000.0, 1200.0), vec2(700.0, 800.0), vec2(480.0, 800.0)] {
        for (scene, set) in FLOODED {
            let mut test = flood(window);
            settle(&mut test);
            set(&mut test);
            let drawn = settle(&mut test);
            let page = test.app.rects.places.iter().find(|(name, _)| name == "content").unwrap().1;
            let on_page = |(clip, shape): (Rect, &Shape)| match shape {
                Shape::Text(text) if page.expand(9.0).contains_rect(clip) && clip.intersects(text.visual_bounding_rect()) => {
                    Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
                }
                _ => None,
            };
            let texts: Vec<(String, Rect)> = flat(&drawn).into_iter().filter_map(on_page).collect();
            for (i, (text, rect)) in texts.iter().enumerate() {
                if rect.right() > page.right() + 1.0 {
                    wrong.insert(format!("{scene} in {window:?}: {text:?} ends {:.0} too far right", rect.right() - page.right()));
                }
                for (other, over) in &texts[i + 1..] {
                    let shared = rect.intersect(*over);
                    if shared.width() > 1.0 && shared.height() > 1.0 {
                        wrong.insert(format!("{scene} in {window:?}: {text:?} and {other:?} lie on each other"));
                    }
                }
            }
        }
    }
    let wrong: Vec<_> = wrong.into_iter().collect();
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

/// Every text with less contrast than [`READABLE_AS_PAINTED`]. The level that a song without timed lyrics does not
/// have is greyed out, and 3 is enough for it.
fn unreadable_as_painted(test: &TestApp, drawn: &Drawn) -> BTreeSet<String> {
    let is_timed = test.app.stage.scene.as_ref().is_none_or(|scene| scene.now.has_lyrics);
    let levels = test.app.rects.places.iter().find(|(name, _)| name == "levels").filter(|_| !is_timed && test.app.shows_detail());
    let is_greyed_out = |text: &str, at: Pos2| text == "Lyrics" && levels.is_some_and(|(_, area)| area.contains(at));
    &unreadable_but(drawn, READABLE_AS_PAINTED, is_greyed_out) | &unreadable(drawn, 3.0)
}

#[test]
fn only_the_level_that_is_not_there_may_be_faint() {
    let faint = |is_timed: bool, moved: f32| {
        let mut test = flood(WINDOW);
        test.app.now_open = true;
        test.frame(vec![]);
        // The chosen level lies on a ground of its own.
        test.app.stage.view.wish(Wish::Level(Level::Song));
        test.app.info_for = Some(2);
        test.app.lyrics = Some(Lyrics { word_times: vec![], plain: "la".into(), synced: if is_timed { vec![(0.0, "la".into())] } else { vec![] } });
        for _ in 0..200 {
            test.frame(vec![]);
        }
        let mut drawn = test.frame(vec![]);
        // 3.5 times as light as the ground
        let faint = Color32::from_rgb(128, 118, 143);
        for clipped in &mut drawn.shapes {
            if let Shape::Text(text) = &mut clipped.shape {
                if ["Lyrics", "Queue", "Full lyrics"].contains(&text.galley.text()) {
                    text.override_text_color = Some(faint);
                }
                if text.galley.text() == "Lyrics" && moved > 0.0 {
                    text.pos.x -= moved;
                    clipped.clip_rect = Rect::EVERYTHING;
                }
            }
        }
        let found = unreadable_as_painted(&test, &drawn);
        ["Lyrics", "Queue", "Full lyrics"].map(|name| found.iter().any(|text| text.starts_with(&format!("{name:?}"))))
    };
    assert_eq!(faint(false, 0.0), [false, true, true], "without timed lyrics");
    assert_eq!(faint(true, 0.0), [true, true, true], "with them");
    assert_eq!(faint(false, 304.0), [true, true, true], "on the tabs");
}

/// The text without its place and its colours.
fn label(found: &str) -> String {
    found.split(" at [").next().unwrap_or_default().to_owned()
}

/// Two contrasts that are the same can be this far apart in a report, which has one decimal.
const ROUNDING: f32 = 0.11;

/// Whether each text of Glass with the same label has more contrast than `found`, also if there is none.
fn is_fainter_than_in(of_glass: &BTreeSet<String>, found: &str) -> bool {
    let contrast = |text: &str| text.rsplit(' ').next().unwrap().parse::<f32>().unwrap();
    of_glass.iter().filter(|text| label(text) == label(found)).all(|text| contrast(found) < contrast(text) - ROUNDING)
}

fn report(theme: &str, scene: &str, found: &BTreeSet<String>) -> Vec<String> {
    found.iter().map(|text| format!("{theme}, {scene}: {text}")).collect()
}

#[test]
fn every_text_can_be_read_in_every_theme() {
    let mut wrong = vec![];
    for (scene, set) in SCENES {
        let unreadable_in = |design: &Design| {
            let mut test = TestApp::new(WINDOW);
            test.pick(design.clone());
            settle(&mut test);
            set(&mut test);
            test.frame(vec![]);
            test.frame(vec![]);
            let drawn = test.frame(vec![]);
            unreadable_as_painted(&test, &drawn)
        };
        // Glass keeps its colours where it is not changed, also the few with less contrast.
        let of_glass = unreadable_in(glass());
        for (theme, design) in themes() {
            let mut found = unreadable_in(&design);
            if theme.starts_with("Glass") {
                found = &found - &of_glass;
            }
            if theme == "sidecar" {
                found.retain(|text| is_fainter_than_in(&of_glass, text));
            }
            wrong.extend(report(theme, scene, &found));
        }
    }
    assert!(wrong.is_empty(), "{} texts:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn glass_on_white_can_be_read_with_every_cover() {
    let glass_on = |window: &str, panel: &str| read(&include_str!("../../theme/glass.toml").replace("background = \"cover\"", window).replace("\"panel\"", panel)).unwrap();
    let white = "background = \"#fff\"";
    let header = "format = 2\nname = \"Test\"\n[main]\nrows = [\"60\", \"1fr\", \"60\"]\nlayout = \"\"\"\ntools\ncontent\ncontrols\n\"\"\"\n[main.tools]\nbackground = \"#fff\"\ncolumns = [\"1fr\", \"44\"]\nlayout = \"search settings\"\n[main.content]\nbackground = \"panel_solid\"\n[main.controls]\nbackground = \"panel_solid\"\n";
    let themes = [("panel", glass_on(white, "\"panel\"")), ("panel_clear", glass_on(white, "\"panel_clear\"")), ("a white header", read(header).unwrap())];
    let bright = [Color32::from_rgb(255, 240, 200), Color32::from_rgb(250, 220, 120), Color32::from_rgb(200, 240, 255)];
    let mut wrong = vec![];
    for (cover, palette) in [("blue", BLUES), ("bright", bright), ("none", DEFAULT_PALETTE)] {
        for (scene, set) in SCENES.iter().filter(|(name, _)| ["home", "songs", "search", "offline and a toast"].contains(name)) {
            let unreadable_in = |design: &Design| {
                let mut test = with_cover(design.clone(), palette);
                set(&mut test);
                unreadable(&settle(&mut test), READABLE_AS_PAINTED)
            };
            let of_glass = unreadable_in(glass());
            let known: BTreeSet<_> = of_glass.iter().map(|text| label(text)).collect();
            for (theme, design) in &themes {
                let mut found = unreadable_in(design);
                found.retain(|text| !known.contains(&label(text)));
                wrong.extend(report(theme, &format!("{scene}, {cover}"), &found));
            }
        }
    }
    assert!(wrong.is_empty(), "{} texts:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn the_chip_for_offline_lets_the_window_through_only_in_glass() {
    let opacity = |design: Design| {
        let mut test = with_cover(design, BLUES);
        test.app.offline = true;
        let drawn = settle(&mut test);
        let all = flat(&drawn);
        let text = all.iter().position(|(_, shape)| matches!(shape, Shape::Text(text) if text.galley.text().starts_with("Offline"))).unwrap();
        all[..text].iter().rev().find_map(|(_, shape)| match shape {
            Shape::Rect(rect) if rect.fill != Color32::TRANSPARENT => Some(rect.fill.a()),
            _ => None,
        })
    };
    let copy = include_str!("../../theme/glass.toml");
    assert_eq!(opacity(Design::clone(glass())), Some(220));
    assert_eq!(opacity(read(&copy.replace("radius = 16", "radius = 4")).unwrap()), Some(220));
    assert_eq!(opacity(read(&copy.replace("background = \"cover\"", "background = \"#fff\"")).unwrap()), Some(255));

    let white = |name: &str, drawing: &str| {
        let text = format!("format = 2\nname = \"Test\"\n[main]\n{drawing}\n[main.{name}]\nbackground = \"#fff\"\n");
        opacity(read(&text).unwrap_or_else(|problem| panic!("{problem}\n{text}")))
    };
    let header = "columns = [\"1fr\", 44]\nrows = [60, \"1fr\", 60]\nlayout = \"\"\"\nsearch settings\ncontent content\ncontrols controls\n\"\"\"";
    assert_eq!(white("search", header), Some(255), "beside the settings button");
    assert_eq!(white("controls", header), Some(220), "far away from it");
    let library = "columns = [\"auto\", \"1fr\"]\nrows = [\"1fr\", 60]\nlayout = \"\"\"\nnav content\ncontrols controls\n\"\"\"";
    assert_eq!(white("content", library), Some(255), "the settings button is in the library");
}

#[test]
fn an_unchanged_frame_looks_for_no_colour() {
    let mut wrong = vec![];
    let white_glass = read(&include_str!("../../theme/glass.toml").replace("\"panel\"", "\"#fff\"").replace("source = \"cover\"", "source = \"fixed\"\naccent = \"#3ddc97\"")).unwrap();
    for (source, design) in [("Glass", white_glass), ("fixed", duo(&format!("source = \"fixed\"\n{PAPER}"), Background::Cover)), ("cover", duo("", Background::Cover))] {
        for (scene, set) in SCENES {
            let mut test = with_cover(design.clone(), BLUES);
            set(&mut test);
            settle(&mut test);
            let before = COMPARED.get();
            test.frame(vec![]);
            let count = COMPARED.get() - before;
            if count > 0 {
                wrong.push(format!("{source}, {scene}: {count}"));
            }
        }
    }
    assert!(wrong.is_empty(), "colours compared:\n{}", wrong.join("\n"));
}

#[test]
fn the_words_below_the_large_cover_can_be_read_on_its_reflection() {
    let own = "[detail]\nbackground = \"cover\"\nlayout = \"\"\"\ncover\ntitle\nartist\ncontrols\n\"\"\"\nrows = [\"400\", \"40\", \"30\", \"60\"]\ncolumns = [\"400\"]\n\
        [detail.cover]\neffects = true\n[detail.title]\ncolor = \"#ffb454\"\n";
    for colors in ["", PAPER] {
        let design = read(&format!("format = 2\nname = \"Test\"\n[colors]\nrecipe = \"duo\"\n{colors}{own}")).unwrap();
        let mut test = with_cover(design, BLUES);
        test.app.now_open = true;
        let drawn = settle(&mut test);
        let strength = test.app.cover3d.mirrored;
        assert!(strength > 0.0);
        let below = window_ground(Background::Cover);
        for (wanted, text) in ["Song 2", "Artist 2"].into_iter().zip(["title", "artist"]) {
            let color = flat(&drawn).iter().find_map(|(_, shape)| match shape {
                Shape::Text(shape) if shape.galley.text() == wanted => Some(shape.galley.job.sections[0].format.color).filter(|color| *color != Color32::PLACEHOLDER).or(Some(shape.fallback_color)),
                _ => None,
            });
            for seen in below.mirroring(file_look().duo.unwrap().mid, &ends_between(ENDS), strength).flatten() {
                let contrast = contrast(color.unwrap(), seen);
                assert!(contrast >= READABLE_AS_PAINTED, "{text} {color:?} on {seen:?} is {contrast}");
            }
        }
    }
}

#[test]
fn a_cover_on_a_background_of_its_own_forgets_the_reflection_of_the_theme_before() {
    let view = "[detail]\nbackground = \"cover\"\nlayout = \"\"\"\ncover\ncontrols\n\"\"\"\nrows = [\"400\", \"60\"]\ncolumns = [\"400\"]\n[detail.cover]\neffects = true\n";
    let theme = |more: &str| read(&format!("format = 2\nname = \"Test\"\n[colors]\nrecipe = \"duo\"\n{view}{more}")).unwrap();
    let mut test = with_cover(theme(""), BLUES);
    test.app.now_open = true;
    for (color, own) in [("#808080", Color32::from_gray(0x80)), ("#101010", Color32::from_gray(0x10))] {
        test.app.cover3d.mirrored = 0.0;
        test.pick(theme(&format!("background = \"{color}\"\n")));
        settle(&mut test);
        let wanted = mirror(Ground::flat(own), test.app.cover_ends).strength;
        assert!(wanted > 0.0);
        assert_eq!(test.app.cover3d.mirrored, wanted, "{color}");
    }
}

#[test]
fn every_text_can_be_read_under_the_pointer() {
    let mut wrong = BTreeSet::new();
    let mut of_glass: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (theme, design) in std::iter::once(("built-in Glass", Design::clone(glass()))).chain(themes().into_iter().take(10)) {
        for (scene, set) in SCENES.iter().filter(|(name, _)| ["songs", "library", "queue in the drawer", "the wall", "more", "settings menu", "song menu", "equalizer on", "create", "sign-in code"].contains(name)) {
            let mut test = TestApp::new(WINDOW);
            test.pick(design.clone());
            settle(&mut test);
            set(&mut test);
            test.frame(vec![]);
            let places: BTreeSet<_> = flat(&test.frame(vec![]))
                .iter()
                .filter_map(|(clip, shape)| match shape {
                    Shape::Text(text) => Some(text.visual_bounding_rect().center()).filter(|at| clip.contains(*at)),
                    _ => None,
                })
                .map(|at| (at.x as i32, at.y as i32))
                .collect();
            for (x, y) in places {
                test.frame(vec![Event::PointerMoved(pos2(x as f32, y as f32))]);
                for _ in 0..3 {
                    test.frame(vec![]);
                }
                let drawn = test.frame(vec![]);
                let mut found = unreadable_as_painted(&test, &drawn);
                // The heart of the liked songs steps back with its tile, as in Glass.
                found.retain(|text| !text.starts_with(&format!("{:?}", crate::ui::icons::HEART)));
                if theme == "built-in Glass" {
                    of_glass.entry(scene).or_default().extend(found);
                    continue;
                }
                let of_glass = &of_glass[scene];
                if theme.starts_with("Glass") {
                    // It lies on the cover, which has not arrived here.
                    let on_the_cover = format!("{:?}", crate::ui::icons::ARROWS_OUT_SIMPLE);
                    let known: BTreeSet<_> = of_glass.iter().map(|text| label(text)).collect();
                    found.retain(|text| !known.contains(&label(text)) && !text.starts_with(&on_the_cover));
                }
                if theme == "sidecar" {
                    found.retain(|text| is_fainter_than_in(of_glass, text));
                }
                wrong.extend(report(theme, scene, &found));
            }
        }
    }
    let wrong: Vec<_> = wrong.into_iter().collect();
    assert!(wrong.is_empty(), "{} texts:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn an_elements_colour_is_for_all_its_text() {
    let elements = "[main]\nlayout = \"\"\"\ncontent queue\ncontrols settings\n\"\"\"\ncolumns = [\"1fr\", \"auto\"]\n[main.queue]\nbackground = \"panel\"\ncolor = \"#ffd000\"\n";
    for colors in ["", "[colors]\nrecipe = \"duo\"\nsource = \"fixed\"\ndark = \"#1b1030\"\nlight = \"#d9c8ff\"\n"] {
        let mut test = TestApp::new(WINDOW);
        test.app.queue_open = true;
        test.pick(read(&format!("format = 2\nname = \"Test\"\n{colors}{elements}")).unwrap());
        let drawn = settle(&mut test);
        let color_of = |wanted: &str| {
            flat(&drawn).iter().find_map(|(_, shape)| match shape {
                Shape::Text(text) if text.galley.text() == wanted => {
                    let color = text.galley.job.sections[0].format.color;
                    Some(if color == Color32::PLACEHOLDER { text.fallback_color } else { color })
                }
                _ => None,
            })
        };
        let yellow = Color32::from_rgb(255, 208, 0);
        assert_eq!(color_of("Queue"), Some(yellow), "a heading");
        assert_eq!(color_of("Song 3"), Some(yellow));
        let dim = color_of("Artist 3").unwrap();
        assert!(dim.r() > dim.b() && dim.r() < 255 && dim.is_opaque(), "{dim:?}");
        assert_eq!(color_of("Your playlists"), color_of("Morning"), "the page next to it keeps its own");
        assert_ne!(color_of("Morning"), Some(yellow));
        assert_ne!(look().text, yellow);
    }
}

#[test]
fn a_menu_of_an_element_has_the_colours_of_menus() {
    let mut test = TestApp::new(WINDOW);
    let text = "format = 2\nname = \"Test\"\n[colors]\nrecipe = \"duo\"\nsource = \"fixed\"\ndark = \"#1b1030\"\nlight = \"#d9c8ff\"\n\
        [main]\nlayout = \"\"\"\nsearch\ncontent\ncontrols\nsettings\n\"\"\"\nrows = [\"44\", \"1fr\", \"60\", \"44\"]\n\
        [main.content]\nbackground = \"#fff\"\ncolor = \"#700\"\n[main.search]\nbackground = \"#fff\"\ncolor = \"#700\"\n";
    test.pick(read(text).unwrap());
    test.open_songs(5);
    let place = settle(&mut test).texts("Song 4").last().unwrap().center();
    let menu = test.press(place, PointerButton::Secondary);
    assert!(menu.contains("Add to queue"), "the menu is open");
    assert_eq!(unreadable(&menu, READABLE_AS_PAINTED), BTreeSet::new());
    let colors = |drawn: &Drawn, wanted: &str| -> Vec<Color32> {
        flat(drawn).iter().filter_map(|(_, shape)| match shape {
            Shape::Text(text) if text.galley.text().contains(wanted) => {
                let color = text.galley.job.sections[0].format.color;
                Some(if color == Color32::PLACEHOLDER { text.fallback_color } else { color })
            }
            _ => None,
        }).collect()
    };
    assert_eq!(colors(&menu, "Add to queue"), [look().text]);

    let mut test = TestApp::new(WINDOW);
    test.pick(read(text).unwrap());
    settle(&mut test);
    test.app.cfg.recent_searches = vec!["neon".into()];
    test.app.focus_search(&test.ctx);
    test.frame(vec![]);
    let list = settle(&mut test);
    assert_eq!(colors(&list, "neon"), [look().text]);
    assert_eq!(unreadable(&list, READABLE_AS_PAINTED), BTreeSet::new());
}

#[test]
fn a_hovered_artist_in_glass_is_underlined_as_before() {
    let mut test = TestApp::new(WINDOW);
    let place = test.frame(vec![]).texts("Artist 2")[0].center();
    test.frame(vec![Event::PointerMoved(place)]);
    let drawn = test.frame(vec![]);
    let text = Look::glass(Song::default()).text;
    let lines = flat(&drawn).into_iter().filter(|(_, shape)| matches!(shape, Shape::LineSegment { points, stroke } if stroke.color == text && (points[0].y - place.y).abs() < 14.0));
    assert_eq!(lines.count(), 1);
}
