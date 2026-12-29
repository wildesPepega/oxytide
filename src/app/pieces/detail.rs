//! What only the full-screen player shows, and the large cover with its effects.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::emath::GuiRounding;
use eframe::egui::{self, Galley, RichText, Vec2};

use super::header::top_tile;
use super::player::picture_size;
use super::{corner, Drawer, Reader, Want};
use crate::app::{paint_cover_r, App, NowTab, COVER_NOW};
use crate::lyrics::{fronts, paint_sung, UNSUNG};
use crate::model::{Artist, Track};
use crate::theme::layout::Align;
use crate::theme::look;
use crate::theme::parts::{Element, Options, Piece, TabsStyle};
use crate::theme::read::has;
use crate::ui::{self, icons, pointer_on_hover};

pub const CLOSE: f32 = 38.0;
/// What Glass gives the large title and the large artist.
pub const TITLE: f32 = 28.0;
pub const ARTIST: f32 = 17.0;
/// The sung line on its own.
pub const LINE: f32 = 15.0;
const TABS: [NowTab; 2] = [NowTab::Lyrics, NowTab::Credits];

impl App {
    /// In a view with levels, one of them is called "Lyrics".
    pub(super) fn tab_labels(&self, ui: &egui::Ui) -> [&'static str; 2] {
        let view = self.shown_view(&self.design).drawing(ui.ctx().screen_rect().width());
        [if has(view,&|piece| piece.element == Element::Levels) { "Full lyrics" } else { "Lyrics" }, "Credits"]
    }

    pub(super) fn tabs_size(&self, ui: &egui::Ui) -> Vec2 {
        ui::segmented_size(ui, &self.tab_labels(ui))
    }

    pub(super) fn piece_close(&mut self, ui: &mut egui::Ui) {
        // an icon-only tile in the look of the home and settings buttons
        let (tile, resp) = ui.allocate_exact_size(Vec2::splat(CLOSE), egui::Sense::click());
        pointer_on_hover(&resp);
        top_tile(ui, tile, resp.hovered(), false, icons::ARROWS_IN_SIMPLE, 18.0, look().text, egui::FontFamily::Proportional);
        if resp.on_hover_text("Minimize (Esc)").clicked() {
            // while the view opens and has been turned back, it opens it again
            self.now_open = !self.now_open;
        }
    }

    pub(super) fn piece_tabs(&mut self, ui: &mut egui::Ui, style: TabsStyle) {
        let drawers = [Drawer::Text, Drawer::Credits];
        let selected = match style {
            TabsStyle::Switch => Some(usize::from(self.now_tab != NowTab::Lyrics)),
            TabsStyle::Drawer => drawers.iter().position(|drawer| self.drawer == Some(*drawer)),
        };
        let clicked = ui::segmented(ui, ui.id().with("tabs"), &self.tab_labels(ui), selected);
        match (clicked, style) {
            (Some(i), TabsStyle::Switch) => self.now_tab = TABS[i],
            (Some(i), TabsStyle::Drawer) => self.open_drawer(drawers[i]),
            (None, _) => {}
        }
    }

    pub(super) fn cover_with_effects(&mut self, ui: &mut egui::Ui, piece: &Piece, track: &Track) {
        let cover_rect = ui.max_rect();
        let big = track.cover_url(picture_size(cover_rect));
        let url = match &big {
            Some(u) if self.textures.contains_key(u) => Some(u.clone()),
            _ => track.cover_url(COVER_NOW),
        };
        let best = self.animated.texture(track.id).or_else(|| big.as_ref().and_then(|u| self.textures.get(u)).map(eframe::egui::TextureHandle::id));
        let small = track.cover_url(COVER_NOW).and_then(|u| self.textures.get(&u)).map(eframe::egui::TextureHandle::id);
        let age = self.track_changed.elapsed().as_secs_f32();
        let textures = &self.textures;
        self.cover3d.reflection = self.cfg.cover_reflection;
        self.cover3d.holo = self.cfg.cover_holo;
        self.cover3d.radius = piece.style.radius.unwrap_or(look().radius);
        self.cover3d.show(
            ui,
            cover_rect,
            track.id,
            best,
            small,
            age,
            self.cover_flood_secs,
            self.cfg.cover_effect,
            |ui, rect| {
                paint_cover_r(ui, textures, url.as_deref(), rect, corner(piece.style.radius));
            },
        );
    }

    pub(super) fn piece_lyrics(&mut self, ui: &mut egui::Ui) {
        let detail = self.design.detail.drawing(ui.ctx().screen_rect().width());
        // Another theme may have had a switch, and nothing here would lead back from the credits.
        let has_switch = has(detail, &|piece| piece.options == Options::Tabs(TabsStyle::Switch));
        self.track_info(ui, if has_switch { self.now_tab } else { NowTab::Lyrics });
    }

    /// The same with a scroll position of its own: a column with other lyrics can lie beside the drawer.
    pub(super) fn drawer_info(&mut self, ui: &mut egui::Ui, tab: NowTab) {
        let needed_below = self.lyrics_needed;
        std::mem::swap(&mut self.lyrics_view, &mut self.drawer_lyrics);
        self.track_info(ui, tab);
        std::mem::swap(&mut self.lyrics_view, &mut self.drawer_lyrics);
        let needed_here = self.lyrics_needed.filter(|_| tab == NowTab::Lyrics).map(|(song, _)| (song, Reader::Drawer));
        self.lyrics_needed = needed_below.or(needed_here);
    }

    fn track_info(&mut self, ui: &mut egui::Ui, tab: NowTab) {
        self.load_track_info();
        match tab {
            NowTab::Lyrics => {
                self.need_lyrics();
                if let Some(t) = self.lyrics_panel(ui) {
                    self.seek(t);
                }
            }
            NowTab::Credits => {
                let person = self.credits_panel(ui);
                self.wants.extend(person.map(Want::Artist));
            }
        }
    }

    /// Asks for the lyrics and credits of a song that has not been shown yet.
    pub(super) fn load_track_info(&mut self) {
        let id = self.current.as_ref().map(|t| t.id);
        if self.info_for != id {
            self.info_for = id;
            self.tidal_lyrics = None;
            self.show_lyrics(None);
            self.credits = None;
            self.lyrics_view.clear();
            self.drawer_lyrics.clear();
            if let Some(track_id) = id {
                self.load_info_of(track_id);
            }
        }
    }

    /// They can be seen in this frame, or in a moment on another level.
    pub(super) fn need_lyrics(&mut self) {
        let reader = if self.draws_detail() { Reader::Detail } else { Reader::Main };
        self.lyrics_needed = self.current.as_ref().map(|song| (song.id, reader));
    }

    /// Lyrics with the currently sung line highlighted; returns a clicked line's time.
    fn lyrics_panel(&mut self, ui: &mut egui::Ui) -> Option<f64> {
        let is_timed = self.set_timed_lines();
        let Some(lyrics) = &self.lyrics else {
            ui.add_space(40.0);
            ui.horizontal(|ui| {
                ui::spinner(ui);
                ui.label(RichText::new("Loading lyrics…").color(look().text_dim));
            });
            return None;
        };
        if !is_timed && lyrics.plain.trim().is_empty() {
            ui.add_space(40.0);
            ui.label(RichText::new("No lyrics available for this track.").size(16.0).color(look().text_dim));
            return None;
        }

        if !is_timed {
            egui::ScrollArea::vertical().id_salt("lyrics_scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.add_space(ui.available_height() * 0.2);
                for line in lyrics.plain.lines() {
                    ui.add(egui::Label::new(RichText::new(line).size(24.0).color(look().text)));
                }
                ui.add_space(40.0);
            });
            return None;
        }
        let time = self.lyric_time();
        self.lyrics_view.depth = self.cfg.lyric_depth;
        self.lyrics_view.show(ui, time, self.runs())
    }

    /// Whether the song has any with a time that can be.
    pub(super) fn set_timed_lines(&mut self) -> bool {
        let Some(lyrics) = self.lyrics.as_ref().filter(|lyrics| !lyrics.synced.is_empty()) else {
            self.lyrics_view.clear();
            return false;
        };
        let id = self.current.as_ref().map_or(0, |t| t.id);
        if self.lyrics_view.track != Some(id) || self.lyrics_view.rev != self.lyrics_rev {
            self.lyrics_view.set(id, self.lyrics_rev, lyrics, self.duration);
        }
        !self.lyrics_view.lines.is_empty()
    }

    /// Before a view that shows the sung line: says which one it is, and draws again when the next one starts.
    pub(super) fn time_lyrics(&mut self, ctx: &egui::Context) {
        self.load_track_info();
        self.lyrics_view.sung = None;
        if !self.set_timed_lines() {
            return;
        }
        let time = self.lyric_time();
        let next = self.lyrics_view.follow(time);
        if let Some(wait) = next.filter(|_| self.runs()) {
            ui::repaint_in(ctx, Duration::from_secs_f64(wait));
        }
    }

    /// Nothing before the first line and where nobody sings.
    pub(super) fn sung_line(&self) -> Option<String> {
        let line = &self.lyrics_view.lines[self.lyrics_view.sung?];
        (!line.words.is_empty()).then(|| line.words.join(" "))
    }

    /// The sung line in as many rows as there is room for, up to `most`.
    fn sung_line_galley(&self, ui: &egui::Ui, piece: &Piece, room: Vec2, most: usize) -> Option<Arc<Galley>> {
        let text = self.styled(ui, self.sung_line()?, piece, None);
        let mut job = text.into_layout_job(ui.style(), egui::TextStyle::Body.into(), egui::Align::Center);
        let row = ui.fonts(|fonts| job.sections.iter().map(|section| fonts.row_height(&section.format.font_id)).fold(0.0, f32::max));
        job.wrap.max_width = room.x;
        // Tracks add up to a hair less than asked for.
        job.wrap.max_rows = (((room.y + 0.05) / row.round_to_pixels(ui.pixels_per_point())) as usize).clamp(1, most);
        job.halign = match piece.style.align {
            Align::Start => egui::Align::Min,
            Align::Center => egui::Align::Center,
            Align::End => egui::Align::Max,
        };
        Some(ui.fonts(|fonts| fonts.layout_job(job)))
    }

    pub(super) fn sung_line_size(&self, ui: &egui::Ui, piece: &Piece, room: Vec2, most_rows: usize) -> Vec2 {
        self.sung_line_galley(ui, piece, room, most_rows).map_or(Vec2::ZERO, |galley| galley.size().min(room))
    }

    pub(super) fn piece_sung_line(&self, ui: &egui::Ui, piece: &Piece, room: Vec2) {
        let Some(galley) = self.sung_line_galley(ui, piece, room, usize::MAX) else { return };
        let area = ui.max_rect();
        let x = match piece.style.align {
            Align::Start => area.left(),
            Align::Center => area.center().x,
            Align::End => area.right(),
        };
        let pos = egui::pos2(x, area.top());
        let Some(letters) = self.lyrics_view.letters_sung else {
            ui.painter().galley(pos, galley, look().text);
            return;
        };
        let soft = galley.rows.first().map_or(0.0, |row| row.height() * 0.2);
        paint_sung(ui.painter(), pos, &galley, &fronts(&galley, letters), soft, [look().text, look().text.gamma_multiply(UNSUNG)]);
    }

    /// Whether the place in the song moves on by itself.
    pub(in crate::app) fn runs(&self) -> bool {
        self.playing && !self.finished && self.loading.is_none() && !self.scrubbing
    }

    /// The place in the song that is heard now, the same in the whole frame.
    pub(in crate::app) fn heard_position(&mut self) -> f64 {
        if let Some(place) = self.sought_place() {
            self.heard.put(place);
            return place;
        }
        self.heard.follow(self.position);
        self.heard.runs_at(self.mixing.speed(self.position));
        self.heard.step(self.frame_at, self.runs())
    }

    fn lyric_time(&mut self) -> f64 {
        self.heard_position() + self.lyric_shift()
    }

    pub(super) fn lyric_shift(&self) -> f64 {
        f64::from(self.cfg.lyric_offset_ms) / 1000.0
    }

    /// Songwriters, performers and crew; returns a clicked person who has an artist page.
    fn credits_panel(&mut self, ui: &mut egui::Ui) -> Option<Artist> {
        let l = look();
        let Some(groups) = self.credits.clone() else {
            ui.add_space(40.0);
            ui.horizontal(|ui| {
                ui::spinner(ui);
                ui.label(RichText::new("Loading credits…").color(l.text_dim));
            });
            return None;
        };
        if groups.is_empty() {
            ui.add_space(40.0);
            ui.label(RichText::new("No credits available for this track.").size(16.0).color(l.text_dim));
            return None;
        }
        let mut groups = groups;
        groups.sort_by_key(|g| credit_priority(&g.role));

        let mut clicked = None;
        egui::ScrollArea::vertical()
            .id_salt("credits_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(12.0);
                for group in &groups {
                    ui.label(ui::strong(RichText::new(credit_role(&group.role)).size(12.5).color(l.accent)));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (i, (name, id)) in group.people.iter().enumerate() {
                            if i > 0 {
                                ui.label(RichText::new(", ").size(18.0).color(l.text_dim));
                            }
                            let label = egui::Label::new(RichText::new(name).size(18.0));
                            match id {
                                Some(id) => {
                                    let resp = ui.add(label.sense(egui::Sense::click()));
                                    if resp.hovered() {
                                        resp.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                        let y = resp.rect.bottom() - 1.0;
                                        ui.painter().line_segment(
                                            [egui::pos2(resp.rect.left(), y), egui::pos2(resp.rect.right(), y)],
                                            egui::Stroke::new(1.0_f32, l.text),
                                        );
                                    }
                                    if resp.clicked() {
                                        clicked = Some(Artist { id: *id, name: name.clone(), picture: None });
                                    }
                                }
                                None => {
                                    ui.add(label);
                                }
                            }
                        }
                    });
                    ui.add_space(14.0);
                }
            });
        clicked
    }
}

/// Vocals first, then writers, then producers, then the rest.
fn credit_priority(role: &str) -> u8 {
    let r = role.to_lowercase();
    if r.contains("vocal") || r.contains("singer") || r.contains("main artist") {
        0
    } else if r.contains("composer") || r.contains("lyricist") || r.contains("writer") {
        1
    } else if r.contains("producer") {
        2
    } else {
        3
    }
}

fn credit_role(role: &str) -> String {
    role.to_uppercase()
}

#[cfg(test)]
pub mod tests {
    use std::time::Duration;

    use eframe::egui::{pos2, vec2, Color32, ColorImage, Event, FontId, Key, Modifiers, PointerButton, Pos2, Rect, Shape, TextureId, TextureOptions, Vec2};

    use super::super::tests::{flood, glass, only, place, themed, COVER, FREE, WINDOW};
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::View as Page;
    use crate::audio::{Audio, AudioEv};
    use crate::model::{CreditGroup, Lyrics};
    use crate::net::{Cmd, Ev};
    use crate::relief_gl::State;
    use crate::theme::files::FLOOD;
    use crate::theme::read::read;
    use crate::ui::{display_family, icons};

    const CLOSE: Pos2 = pos2(57.0, 105.0);

    fn open(mut test: TestApp) -> TestApp {
        test.app.now_open = true;
        test.app.playing = false;
        test.frame(vec![]);
        test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: [(0.0, "Alpha"), (99.0, "Beta"), (150.0, "Gamma")].map(|(at, line)| (at, line.into())).into() });
        test.app.credits = Some(vec![CreditGroup { role: "Composer".into(), people: vec![("Clara".into(), Some(7)), ("Robert".into(), None)] }]);
        test.frame(vec![]);
        test
    }

    /// `detail` is the whole section `[detail]` and the sections in it.
    pub fn detailed(detail: &str) -> TestApp {
        let mut test = TestApp::new(WINDOW);
        test.pick(read(&format!("format = 2\nname = \"Test\"\n[detail]\n{detail}")).unwrap_or_else(|problem| panic!("{problem}")));
        open(test)
    }

    /// Gives the app the picture of a song in this size, and says which one it is.
    pub fn load(test: &mut TestApp, id: u64, size: u32) -> TextureId {
        let url = song(id).cover_url(size).unwrap();
        let texture = test.ctx.load_texture(url.clone(), ColorImage::new([1, 1], Color32::RED), TextureOptions::LINEAR);
        let picture = texture.id();
        test.app.textures.insert(&url, texture, 4);
        picture
    }

    pub fn play(test: &mut TestApp, id: u64) {
        test.app.queue_index = id as usize - 1;
        test.app.current = Some(song(id));
        test.app.track_changed = std::time::Instant::now();
    }

    pub fn pictures(drawn: &Drawn) -> Vec<(f32, TextureId)> {
        let all = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
            Shape::Rect(shape) => shape.brush.as_ref().map(|brush| (shape.rect.width().round(), brush.fill_texture_id)),
            _ => None,
        });
        all.collect()
    }

    /// Where the shaders may paint.
    pub fn effects(drawn: &Drawn) -> Vec<Rect> {
        let all = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
            Shape::Callback(callback) => Some(callback.rect),
            _ => None,
        });
        all.collect()
    }

    fn asked_for_the_large_picture(test: &mut TestApp) -> bool {
        let large = song(2).cover_url(750).unwrap();
        std::iter::from_fn(|| test.commands.try_recv().ok()).any(|cmd| matches!(cmd, Cmd::Image(url) if url == large))
    }

    /// Where the picture `id` and the text `text` are among the shapes, and what the picture is clipped to.
    fn picture_and_text(drawn: &Drawn, id: TextureId, text: &str) -> (usize, Rect, usize) {
        let picture = drawn.shapes.iter().position(|clipped| {
            matches!(&clipped.shape, Shape::Rect(shape) if shape.brush.as_ref().is_some_and(|brush| brush.fill_texture_id == id))
        });
        let word = drawn.shapes.iter().position(|clipped| matches!(&clipped.shape, Shape::Text(shape) if shape.galley.text() == text));
        let picture = picture.expect("no picture");
        (picture, drawn.shapes[picture].clip_rect, word.expect("no text"))
    }

    #[test]
    fn a_relief_without_shaders_is_the_flat_cover_below_the_rest() {
        // Beside each, what its cell alone would not let it paint on: the window, or else the card.
        let layouts = [
            ("layout = \"title relief\"\n", vec2(1400.0, 890.0)),
            ("layout = \"title bar\"\n[detail.bar]\nbackground = \"#123456\"\nlayout = \"relief\\nlevels\\ntimeline\"\n", vec2(700.0, 800.0)),
            // the text comes first in the group too
            ("layout = \"bar\"\n[detail.bar]\nbackground = \"#123456\"\nlayout = \"title\\nrelief\"\n", vec2(1400.0, 890.0)),
        ];
        for (layout, reach) in layouts {
            let mut test = detailed(layout);
            test.app.stage.painter.set_state(State::Failed);
            let picture = load(&mut test, 2, 750);
            test.frame(vec![]);
            let drawn = test.frame(vec![]);
            let (cover, clip, title) = picture_and_text(&drawn, picture, "Song 2");
            assert!(cover < title, "{layout}");
            assert!(clip.width() > reach.x && clip.height() > reach.y, "{layout}: {clip:?}");
            assert_eq!(effects(&drawn), Vec::<Rect>::new(), "{layout}");
        }
    }

    #[test]
    fn a_relief_is_not_mirrored_on_the_card() {
        let text = "format = 2\nname = \"Test\"\n[detail]\nlayout = \"relief cover\"\n[detail.cover]\neffects = true\n";
        let design = read(text).unwrap();
        let mirrored = super::super::mirrored_cover(&design.detail.wide);
        assert_eq!(mirrored.map(|(cell, _)| cell.name.as_str()), Some("cover"));
    }

    #[test]
    fn the_close_button_stays_in_the_corner_over_a_relief() {
        let corner = |name: &str| {
            let mut test = detailed(&format!("layout = \"{name}\"\n[detail.{name}]\nalign = \"end\"\nvalign = \"start\"\n"));
            only(&test.frame(vec![]), icons::ARROWS_IN_SIMPLE)
        };
        assert_eq!(corner("relief"), corner("cover"));
    }

    #[test]
    fn controls_have_the_same_ids_in_both_views() {
        for start in [false, true] {
            let mut test = glass();
            test.app.now_open = start;
            test.app.cfg.shuffle = false;
            let shuffle = pos2(628.0, 833.0);
            let button = |pressed| Event::PointerButton { pos: shuffle, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            test.frame(vec![Event::PointerMoved(shuffle)]);
            test.frame(vec![button(true)]);
            test.app.now_open = !start;
            test.frame(vec![]);
            test.frame(vec![button(false)]);
            assert!(test.app.cfg.shuffle, "started with the detail view open: {start}");
        }
    }

    #[test]
    fn closing_the_detail_view_works_by_button_escape_and_bar() {
        for spot in [CLOSE, COVER, FREE[0]] {
            let mut test = open(glass());
            only(&test.frame(vec![]), icons::ARROWS_IN_SIMPLE);
            let drawn = test.click(spot);
            assert!(!test.app.now_open, "{spot:?}");
            assert!(!drawn.contains(icons::ARROWS_IN_SIMPLE), "{spot:?}");
        }
        let mut test = open(glass());
        let escape = Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        assert!(!test.frame(vec![escape]).contains(icons::ARROWS_IN_SIMPLE));
        assert!(!test.app.now_open);
    }

    #[test]
    fn glass_keeps_its_player() {
        let mut test = open(glass());
        // the lyrics glide by themselves
        (test.app.playing, test.app.now_tab) = (true, crate::app::NowTab::Credits);
        test.app.track_changed -= Duration::from_secs(10);
        load(&mut test, 2, 750);
        let drawn = (0..80).map(|_| test.frame(vec![])).last().unwrap();
        assert_eq!(effects(&drawn).len(), 1, "the large cover alone");
        assert!(test.app.stage.scene.is_none() && !test.app.stage.is_open);
        let asked = drawn.repaint.as_secs_f32();
        assert!((asked - 0.016).abs() < 0.001, "{asked}");
        assert!(["Lyrics", "Credits"].iter().all(|tab| drawn.contains(tab)) && !drawn.contains("Full lyrics"));
    }

    #[test]
    fn the_lyrics_of_glass_are_drawn_at_full_speed_only_while_they_move() {
        let mut test = open(glass());
        (test.app.playing, test.app.position) = (true, 12.0);
        test.app.track_changed -= Duration::from_secs(10);
        let settled = (0..200).map(|_| test.frame(vec![])).last().unwrap();
        assert!(settled.contains("Alpha"), "there are no lyrics");
        assert!(settled.repaint > Duration::from_millis(15), "{:?}", settled.repaint);
        test.app.position = 120.0;
        assert_eq!((0..3).map(|_| test.frame(vec![]).repaint).last(), Some(Duration::ZERO), "they glide");
    }

    #[test]
    fn a_theme_change_keeps_the_view_open() {
        let mut test = open(flood(WINDOW));
        assert!(test.app.stage.scene.is_some());
        test.app.cfg.theme = crate::theme::files::GLASS.into();
        let drawn = (0..5).map(|_| test.frame(vec![])).last().unwrap();
        assert!(test.app.shows_detail() && test.app.stage.scene.is_none() && drawn.contains("Lyrics"));
        test.app.cfg.theme = FLOOD.into();
        test.wait_for_fonts();
        assert!(test.app.shows_detail() && test.app.stage.scene.is_some());
    }

    #[test]
    fn signing_out_closes_it() {
        let mut test = open(flood(WINDOW));
        assert!(test.app.shows_detail());
        test.app.logout();
        let drawn = test.frame(vec![]);
        assert!(!test.app.shows_detail() && !drawn.contains(icons::ARROWS_IN_SIMPLE));
        assert!(!test.app.stage.is_open);
    }

    #[test]
    fn nothing_in_floods_title_row_is_cut() {
        // The second is an interface size of 200 % in the smallest window.
        for window in [vec2(480.0, 300.0), vec2(639.0, 420.0), vec2(640.0, 300.0), vec2(640.0, 400.0), vec2(700.0, 500.0), vec2(899.0, 600.0), vec2(900.0, 600.0), vec2(960.0, 600.0), vec2(1440.0, 300.0), WINDOW, vec2(1920.0, 1080.0), vec2(3840.0, 2160.0)] {
            for title in ["Song 2", "A very long title that no window in the world has enough room for, not even this one"] {
                let mut test = flood(window);
                test.app.current.as_mut().unwrap().title = title.into();
                let drawn = open(test).frame(vec![]);
                let mut texts = vec![title, "Queue", "Song", icons::ARROWS_IN_SIMPLE, icons::PLAY];
                if window.x >= 640.0 {
                    texts.push("Artist 2");
                }
                if window.x >= 900.0 {
                    texts.extend(["Full lyrics", "Credits"]);
                }
                for text in texts {
                    let (rect, clip) = drawn.shapes.iter().find_map(|clipped| match &clipped.shape {
                        Shape::Text(shape) if shape.galley.text() == text => Some((shape.visual_bounding_rect(), clipped.clip_rect)),
                        _ => None,
                    }).unwrap_or_else(|| panic!("{window:?}: no {text}"));
                    let seen = clip.intersect(Rect::from_min_size(Pos2::ZERO, window)).expand(0.5);
                    assert!(seen.contains_rect(rect), "{window:?}, {text}: {rect:?} in {seen:?}");
                }
            }
        }
    }

    #[test]
    fn the_drawer_with_all_the_lyrics_is_called_full_lyrics() {
        let drawn = open(flood(WINDOW)).frame(vec![]);
        assert_eq!(["Full lyrics", "Credits", "Text"].map(|tab| drawn.texts(tab).len()), [1, 1, 0]);
        let drawn = open(glass()).frame(vec![]);
        assert!(drawn.contains("Lyrics") && !drawn.contains("Full lyrics") && !drawn.contains("Text"));
    }

    #[test]
    fn full_lyrics_fits_beside_the_names() {
        let mut test = flood(vec2(900.0, 600.0));
        test.app.current.as_mut().unwrap().title = "A very long title that no window in the world has enough room for".into();
        let mut test = open(test);
        test.frame(vec![]);
        let row = ["names", "tabs", "levels", "close"].map(|name| place(&test, name));
        assert!(row[0].width() >= 200.0, "{row:?}");
        assert!(row.windows(2).all(|two| two[0].right() <= two[1].left()) && row[3].right() <= 900.0, "{row:?}");
    }

    #[test]
    fn floods_title_is_never_smaller_than_the_artist() {
        const SHORT: &str = "Midnight Skyline";
        const LONG: &str = "A Very Long Title That No Window in the World Has Enough Room For (Extended 20th Anniversary Remaster)";
        // The size of the title, and whether there is room for the artist and for all of the short title.
        for (window, wanted, has_artist, is_whole) in [
            (vec2(480.0, 300.0), 24.0, false, false),
            (vec2(639.0, 400.0), 24.0, false, true),
            (vec2(640.0, 400.0), 24.0, true, true),
            (vec2(700.0, 500.0), 24.0, true, true),
            (vec2(899.0, 600.0), 24.0, true, true),
            (vec2(900.0, 600.0), 34.0, true, true),
            (WINDOW, 34.0, true, true),
        ] {
            for title in [SHORT, LONG] {
                let mut test = flood(window);
                test.app.current.as_mut().unwrap().title = title.into();
                let drawn = open(test).frame(vec![]);
                let line = |text: &str| drawn.shapes.iter().find_map(|clipped| match &clipped.shape {
                    Shape::Text(shape) if shape.galley.text() == text => Some((shape.galley.job.sections[0].format.font_id.size, shape.galley.elided)),
                    _ => None,
                });
                let (size, is_cut) = line(title).unwrap_or_else(|| panic!("{window:?}: no title"));
                let artist = line("Artist 2").map(|(size, _)| size);
                assert_eq!((size, artist.is_some()), (wanted, has_artist), "{window:?}, {title}");
                assert!(artist.is_none_or(|artist| artist < size), "{window:?}, {title}: {size} above {artist:?}");
                assert!(title != SHORT || is_cut != is_whole, "{window:?}: the short title, cut: {is_cut}");
            }
        }
    }

    #[test]
    fn without_a_song_there_is_no_detail_view() {
        let mut test = open(glass());
        test.app.current = None;
        let drawn = test.frame(vec![]);
        assert!(drawn.contains("Nothing playing") && !drawn.contains(icons::ARROWS_IN_SIMPLE) && !drawn.contains("Credits"));
    }

    #[test]
    fn the_large_cover_loads_the_large_picture() {
        assert!(asked_for_the_large_picture(&mut open(glass())));
        assert!(!asked_for_the_large_picture(&mut glass()));
        for effects in [false, true] {
            for (size, large) in [(160, false), (161, true)] {
                let mut test = detailed(&format!("layout = \"cover\"\n[detail.cover]\nsize = {size}\neffects = {effects}"));
                assert_eq!(asked_for_the_large_picture(&mut test), large, "{size}, effects {effects}");
            }
        }
    }

    #[test]
    fn a_low_window_keeps_the_large_cover_inside() {
        // The window, the cover if it is larger than 60, and the room for the words.
        let windows = [
            ((960.0, 600.0), Some(223.0), 223.0),
            ((700.0, 500.0), Some(123.0), 180.0),
            // 960 × 600 and 1080 × 720 at an interface size of 125 and 150 %
            ((768.0, 480.0), Some(103.0), 180.0),
            ((640.0, 400.0), None, 180.0),
            ((720.0, 480.0), Some(103.0), 180.0),
            // Half of the card without its padding: 180 do not fit there.
            ((480.0, 300.0), None, 162.0),
        ];
        for (window, size, words) in windows {
            let mut test = TestApp::new(window.into());
            test.app.current.as_mut().unwrap().title = "Bohemian Rhapsody and more".into();
            let mut test = open(test);
            let drawn = test.frame(vec![]);
            let titles: Vec<(Rect, Rect)> = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                Shape::Text(text) if text.galley.job.sections[0].format.font_id.size == super::TITLE => {
                    Some((Rect::from_min_size(text.pos, text.galley.size()), clipped.clip_rect))
                }
                _ => None,
            }).collect();
            let [(title, clip)] = titles[..] else { panic!("{window:?}: {titles:?}") };
            // It ends in "…", at most two letters before the edge.
            assert!(title.width() <= words + 0.1 && title.width() > words - 40.0, "{window:?}: {title:?}, not {words} wide");
            // Without a picture a cover is a plain square, larger than everything else that is one.
            let covers: Vec<Rect> = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                Shape::Rect(shape) if (shape.rect.width() - shape.rect.height()).abs() < 0.1 && shape.rect.width() > 60.0 => Some(shape.rect),
                _ => None,
            }).collect();
            let inner = Rect::from_min_max(pos2(38.0, 86.0), pos2(window.0 - 38.0, window.1 - 130.0));
            assert!(covers.iter().all(|cover| inner.contains_rect(*cover)), "{window:?}: {covers:?}, not in {inner:?}");
            assert_eq!(covers.first().map(|cover| cover.width().round()), size, "{window:?}");
            assert!(covers.iter().all(|cover| (cover.left() - title.left()).abs() < 0.1), "{window:?}: {covers:?} and {title:?}");
            let seen = title.intersect(clip);
            assert!(seen.is_positive() && inner.expand(4.0).contains_rect(seen), "{window:?}: {seen:?}, not in {inner:?}");
        }
    }

    #[test]
    fn a_theme_puts_the_parts_of_the_player_where_it_wants() {
        let mut test = detailed(r#"
            columns = ["1fr", "auto"]
            rows = ["1fr", "auto"]
            layout = "lyrics close\ntabs title"
            [detail.title]
            size = 28
        "#);
        let drawn = test.frame(vec![]);
        let [close, tab, title] = [icons::ARROWS_IN_SIMPLE, "Credits", "Song 2"].map(|text| only(&drawn, text));
        assert!(close.left() > title.left() && title.top() > close.bottom() && tab.top() > close.bottom() && tab.right() < title.left(), "{close:?} {tab:?} {title:?}");
        assert!(drawn.contains("Beta"));
        test.click(tab.center());
        let drawn = test.frame(vec![]);
        assert!(drawn.contains("Clara") && !drawn.contains("Beta"));
        test.click(close.center());
        assert!(!test.app.now_open);
    }

    #[test]
    fn each_of_two_tabs_and_lyrics_takes_clicks() {
        const TWICE: &str = "rows = [\"44\", \"1fr\"]\ncolumns = [\"1fr\", \"1fr\"]\nlayout = \"tabs tabs-2\\nlyrics lyrics-2\"";
        for i in [0, 1] {
            let mut test = detailed(TWICE);
            let line = test.frame(vec![]).texts("Gamma")[i];
            test.click(line.center());
            assert_eq!(test.app.position, 150.0, "{i}");
            let tab = test.frame(vec![]).texts("Credits")[i];
            test.click(tab.center());
            assert_eq!(test.frame(vec![]).texts("Clara").len(), 2, "{i}");
        }
    }

    #[test]
    fn typing_goes_on_when_the_search_leaves_the_detail_view() {
        let mut test = detailed("rows = [\"44\", \"1fr\"]\nlayout = \"search-2\\ntitle\"");
        test.click(pos2(WINDOW.x / 2.0, 22.0));
        for letter in ["a", "b"] {
            test.frame(vec![Event::Text(letter.into())]);
        }
        assert_eq!((test.app.now_open, test.app.search_query.as_str()), (false, "ab"));
    }

    #[test]
    fn a_group_can_have_any_name() {
        let mut test = themed("rows = [\"1fr\", \"88\"]\ncolumns = [\"1fr\", \"44\"]\nlayout = \"\"\"\ncard card\ncontrols settings\n\"\"\"\n[main.card]\nlayout = \"content\"");
        let drawn = test.frame(vec![]);
        assert!(!drawn.contains(icons::ARROWS_IN_SIMPLE) && drawn.contains("Morning"));
    }

    #[test]
    fn a_click_on_a_line_of_the_lyrics_goes_there() {
        let mut test = open(glass());
        let line = test.frame(vec![]).texts("Gamma")[0];
        test.click(line.center());
        assert_eq!(test.app.position, 150.0);
        assert!(test.app.now_open);
    }

    #[test]
    fn the_wheel_moves_the_lyrics_until_they_return() {
        let mut test = open(glass());
        let line = |test: &mut TestApp, events| test.frame(events).texts("Beta")[0].center();
        let sung = line(&mut test, vec![]);
        let wheel = Event::MouseWheel { unit: eframe::egui::MouseWheelUnit::Point, delta: vec2(0.0, 40.0), modifiers: Modifiers::NONE };
        test.frame(vec![Event::PointerMoved(sung)]);
        test.frame(vec![wheel]);
        for _ in 0..10 {
            test.frame(vec![]);
        }
        assert!(line(&mut test, vec![]).y > sung.y + 20.0);
        for _ in 0..60 {
            test.frame(vec![]);
        }
        assert!((line(&mut test, vec![]).y - sung.y).abs() < 1.0);
    }

    #[test]
    fn the_names_below_the_large_cover_lead_to_the_album_and_the_artist() {
        // The large ones come before the small ones in the player bar.
        let find = |test: &mut TestApp, text| *test.frame(vec![]).texts(text).iter().max_by(|a, b| a.height().total_cmp(&b.height())).unwrap();
        for (name, album) in [("Song 2", true), ("Artist 2", false)] {
            let mut test = open(glass());
            let at = find(&mut test, name).center();
            assert!(at.y < 780.0);
            assert_eq!(test.press(at, PointerButton::Secondary).contains("Add to queue"), album, "{name}");
            assert!(test.app.now_open);
            let mut test = open(glass());
            test.click(at);
            assert!(!test.app.now_open);
            assert_eq!((test.app.open_playlist.is_some(), test.app.view == Page::Artist), (album, !album));
        }
    }

    #[test]
    fn a_person_in_the_credits_has_a_page() {
        let mut test = open(glass());
        let tab = only(&test.frame(vec![]), "Credits");
        test.click(tab.center());
        let drawn = test.frame(vec![]);
        assert!(drawn.contains("COMPOSER"));
        test.click(only(&drawn, "Robert").center());
        assert!(test.app.now_open);
        test.click(only(&drawn, "Clara").center());
        assert!(test.app.view == Page::Artist && !test.app.now_open);
    }

    #[test]
    fn a_song_change_asks_for_the_new_lyrics() {
        let mut test = open(glass());
        while test.commands.try_recv().is_ok() {}
        play(&mut test, 3);
        assert!(test.frame(vec![]).contains("Loading lyrics…"));
        let mut asked = std::iter::from_fn(|| test.commands.try_recv().ok());
        assert!(asked.any(|cmd| matches!(cmd, Cmd::LoadTrackInfo { track_id: 3 })));
    }

    #[test]
    fn the_effects_reach_beyond_the_cover_and_below_the_title() {
        let mut test = glass();
        load(&mut test, 2, 750);
        let mut test = open(test);
        let drawn = test.frame(vec![]);
        let reach = effects(&drawn);
        // From the edge of the card to its padding; the cover itself lies from 117 to 640.
        let (left, top, bottom) = (14.0, 86.0, 770.0);
        assert!(matches!(reach[..], [r] if (r.left(), r.top(), r.bottom()) == (left, top, bottom) && r.right() > 740.0), "{reach:?}");
        let place = |wanted: &dyn Fn(&Shape) -> bool| drawn.shapes.iter().position(|clipped| wanted(&clipped.shape)).unwrap();
        let title = place(&|shape| matches!(shape, Shape::Text(text) if text.galley.text() == "Song 2"));
        assert!(place(&|shape| matches!(shape, Shape::Callback(_))) < title);
    }

    #[test]
    fn a_theme_rounds_the_plate_of_the_large_cover() {
        assert_eq!(open(glass()).app.cover3d.corner(), 0.06);
        for (radius, corner) in [(0, 0.0), (28, 0.12)] {
            let test = detailed(&format!("layout = \"cover-large\"\n[detail.cover-large]\nradius = {radius}\neffects = true"));
            assert_eq!(test.app.cover3d.corner(), corner, "radius {radius}");
        }
    }

    /// `settle_fonts` asks for them by these numbers.
    #[test]
    fn glass_draws_the_large_names_in_the_sizes_that_are_settled() {
        let drawn = open(glass()).frame(vec![]);
        for (name, font) in [("Song 2", FontId::new(super::TITLE, display_family())), ("Artist 2", FontId::proportional(super::ARTIST))] {
            let fonts: Vec<&FontId> = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
                Shape::Text(text) if text.galley.text() == name => Some(&text.galley.job.sections[0].format.font_id),
                _ => None,
            }).collect();
            assert!(fonts.contains(&&font), "{name} in {fonts:?}, not in {font:?}");
        }
    }

    const TWO: &str = "columns = [\"1fr\", \"1fr\"]\nlayout = \"cover cover-large\"\n[detail.cover]\nsize = 100\neffects = ONE\n[detail.cover-large]\nsize = 300\neffects = ONE";

    #[test]
    fn only_the_first_cover_with_effects_has_them() {
        let mut test = detailed(&TWO.replace("ONE", "true"));
        let small = load(&mut test, 2, 320);
        let large = load(&mut test, 2, 750);
        assert_ne!(small, large);
        for _ in 0..3 {
            let drawn = test.frame(vec![]);
            assert_eq!(effects(&drawn).len(), 1);
            assert_eq!(pictures(&drawn), [(300.0, large)]);
        }
    }

    #[test]
    fn each_cover_keeps_its_old_picture_until_the_next_is_there() {
        let mut test = detailed(&TWO.replace("ONE", "false"));
        let [small, large] = [320, 750].map(|size| load(&mut test, 2, size));
        assert_eq!(pictures(&test.frame(vec![])), [(100.0, small), (300.0, large)]);
        play(&mut test, 3);
        assert_eq!(pictures(&test.frame(vec![])), [(100.0, small), (300.0, large)]);
        let next_small = load(&mut test, 3, 320);
        assert_eq!(pictures(&test.frame(vec![])), [(100.0, next_small), (300.0, next_small)]);
        let next_large = load(&mut test, 3, 750);
        assert_eq!(pictures(&test.frame(vec![])), [(100.0, next_small), (300.0, next_large)]);
    }

    #[test]
    fn the_effects_come_to_rest_in_every_view() {
        const COVER_IN_MAIN: &str = "columns = [\"1fr\", \"300\"]\nrows = [\"300\", \"44\"]\nlayout = \"\"\"\ncontent cover\ncontrols settings\n\"\"\"\n[main.cover]\neffects = true";
        let mut test = themed(COVER_IN_MAIN);
        test.app.playing = false;
        load(&mut test, 2, 750);
        test.app.track_changed -= Duration::from_secs(10);
        test.frame(vec![Event::PointerMoved(pos2(WINDOW.x - 40.0, 40.0))]);
        for _ in 0..100 {
            test.frame(vec![]);
        }
        let drawn = test.frame(vec![]);
        assert_eq!(effects(&drawn).len(), 1);
        assert!(drawn.repaint > Duration::ZERO, "the cover never stops to tilt");
    }

    /// The sung line in a row that is as high as it needs, above one with the settings button.
    fn sung() -> TestApp {
        let mut test = themed("columns = [\"1fr\"]\nrows = [\"auto\", \"44\", \"1fr\", \"88\"]\nrow_gap = 0\nlayout = \"\"\"\nlyrics\nsettings\ncontent\ncontrols\n\"\"\"\n[main.lyrics]\nstyle = \"line\"\nsize = 20");
        let lines = [(20.0, "Alpha"), (99.0, "Beta"), (150.0, ""), (160.0, "Gamma")];
        test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: lines.map(|(at, line)| (at, line.into())).into() });
        test
    }

    /// How much room the line takes at a time, and which one it is.
    fn line_at(test: &mut TestApp, position: f64) -> (f32, Option<&'static str>) {
        test.app.position = position;
        let drawn = test.frame(vec![]);
        let line = ["Alpha", "Beta", "Gamma"].into_iter().find(|line| drawn.contains(line));
        (test.app.rects.settings.unwrap().top(), line)
    }

    /// Each piece in which `text` is painted: from where to where, and how opaque.
    fn pieces_of(drawn: &Drawn, text: &str) -> Vec<(f32, f32, u8)> {
        let shapes = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
            Shape::Text(shape) if shape.galley.text() == text => {
                let seen = shape.visual_bounding_rect().intersect(clipped.clip_rect);
                seen.is_positive().then_some((seen.left(), seen.right(), shape.override_text_color?.a()))
            }
            _ => None,
        });
        shapes.collect()
    }

    #[test]
    fn the_sung_line_lights_up_word_by_word() {
        let mut test = sung();
        test.app.playing = false;
        let word_times = vec![vec![(20.0, 21.0), (30.0, 30.2), (40.0, 41.0)]];
        test.app.lyrics = Some(Lyrics { word_times, plain: String::new(), synced: vec![(20.0, "Alpha Beta Gamma".into())] });
        let mut at = |position| {
            line_at(&mut test, position);
            pieces_of(&test.frame(vec![]), "Alpha Beta Gamma")
        };
        let [before, all] = [at(20.0), at(60.0)];
        assert!(before.len() == 1 && all.len() == 1 && before[0].2 < 150 && all[0].2 == 255, "{before:?} {all:?}");
        let (left, right) = (all[0].0, all[0].1);
        let mut last = left;
        for (time, share) in [(25.0, 0.31), (30.1, 0.44), (35.0, 0.6), (40.3, 0.8)] {
            let pieces = at(time);
            let lit = pieces.iter().filter(|(.., alpha)| *alpha == 255).map(|(_, to, _)| *to).fold(left, f32::max);
            assert!(lit > last && ((lit - left) / (right - left) - share).abs() < 0.12, "{lit} of {left} to {right} at {time}");
            assert!(pieces.windows(2).all(|pair| (pair[0].1 - pair[1].0).abs() < 0.6 && pair[0].2 >= pair[1].2), "{pieces:?}");
            last = lit;
        }
    }

    #[test]
    fn a_word_is_drawn_all_the_time_only_while_the_song_runs() {
        let mut column = glass();
        column.app.now_open = true;
        for mut test in [sung(), column] {
            test.frame(vec![]);
            // other things move while a song loads
            let mut wait = |has_words: bool, is_loading: bool| {
                let word_times = if has_words { vec![vec![(20.0, 21.0), (30.0, 31.0)]] } else { Vec::new() };
                test.app.lyrics = Some(Lyrics { word_times, plain: String::new(), synced: vec![(20.0, "Alphabet Beta".into())] });
                test.app.lyrics_rev += 1;
                (test.app.playing, test.app.loading) = (true, is_loading.then_some(2));
                let frames = (0..60).map(|_| {
                    test.app.position = 20.3;
                    test.app.heard.put(20.3);
                    test.frame(vec![]).repaint
                });
                frames.last().unwrap()
            };
            let [lines_run, words_run, lines_wait, words_wait] = [(false, false), (true, false), (false, true), (true, true)].map(|(words, loads)| wait(words, loads));
            assert!(words_run.is_zero() && !lines_run.is_zero(), "{words_run:?} {lines_run:?}");
            assert!(words_wait == lines_wait && !words_wait.is_zero(), "{words_wait:?} {lines_wait:?}");
        }
    }

    #[test]
    fn the_light_goes_through_the_rows_of_a_long_line() {
        let words = ["word"; 80].join(" ");
        let mut test = themed("columns = [\"1fr\"]\nrows = [\"200\", \"44\", \"1fr\", \"88\"]\nrow_gap = 0\nlayout = \"\"\"\nlyrics\nsettings\ncontent\ncontrols\n\"\"\"\n[main.lyrics]\nstyle = \"line\"\nsize = 20\nalign = \"center\"");
        test.app.playing = false;
        let word_times = vec![(0..80).map(|i| (f64::from(i), f64::from(i) + 0.2)).collect()];
        test.app.lyrics = Some(Lyrics { word_times, plain: String::new(), synced: vec![(0.0, words.clone())] });
        let shares = [10.5, 40.5, 79.9].map(|position| {
            line_at(&mut test, position);
            let pieces = pieces_of(&test.frame(vec![]), &words);
            let width = |lit: bool| pieces.iter().filter(|(.., alpha)| (*alpha == 255) == lit).map(|(from, to, _)| to - from).sum::<f32>();
            width(true) / (width(true) + width(false))
        });
        for (share, wanted) in shares.into_iter().zip([11.0 / 80.0, 41.0 / 80.0, 1.0]) {
            assert!((share - wanted).abs() < 0.06, "{shares:?}");
        }
    }

    #[test]
    fn the_column_lights_up_word_by_word() {
        let mut test = glass();
        (test.app.playing, test.app.now_open) = (false, true);
        test.frame(vec![]);
        let word_times = vec![vec![(20.0, 20.5), (30.0, 30.2), (40.0, 41.0)]];
        test.app.lyrics = Some(Lyrics { word_times, plain: String::new(), synced: vec![(20.0, "Alpha Beta Gamma".into())] });
        let mut at = |position| {
            test.app.position = position;
            let drawn = (0..3).map(|_| test.frame(vec![])).last().unwrap();
            ["Alpha", "Beta", "Gamma"].map(|word| {
                let alphas = pieces_of(&drawn, word).into_iter().map(|(.., alpha)| alpha);
                alphas.clone().max().zip(alphas.min()).unwrap()
            })
        };
        let [alpha, beta, gamma] = at(30.1);
        assert!(alpha.0 == 255 && alpha.1 == 255, "{alpha:?}");
        assert!(beta.0 == 255 && beta.1 < 150, "{beta:?}");
        assert!(gamma.0 < 150, "{gamma:?}");
        assert!(at(60.0).iter().all(|word| *word == (255, 255)));
    }

    #[test]
    fn lyrics_that_come_again_replace_the_first_ones() {
        let send = |test: &mut TestApp, lines: &[(f64, &str)]| {
            let synced = lines.iter().map(|&(at, line)| (at, line.into())).collect();
            test.events.send(Ev::Lyrics { track_id: 2, lyrics: Some(Lyrics { synced, ..Lyrics::default() }) }).unwrap();
        };
        let mut test = sung();
        test.app.lyrics = None;
        line_at(&mut test, 100.0);
        send(&mut test, &[(0.0, "Alpha"), (99.0, "Beta")]);
        assert_eq!(line_at(&mut test, 100.0).1, Some("Beta"));
        send(&mut test, &[(0.0, "Zulu"), (50.0, "Yankee"), (99.5, "Gamma")]);
        assert_eq!(line_at(&mut test, 100.0).1, Some("Gamma"));
        assert_eq!(test.app.lyrics_view.sung, Some(2));

        let mut column = glass();
        column.app.playing = false;
        column.app.now_open = true;
        column.frame(vec![]);
        send(&mut column, &[(0.0, "Alpha"), (99.0, "Beta")]);
        column.frame(vec![]);
        assert!(column.frame(vec![]).contains("Beta"));
        send(&mut column, &[(0.0, "Gamma")]);
        column.frame(vec![]);
        let drawn = column.frame(vec![]);
        assert!(drawn.contains("Gamma") && !drawn.contains("Beta"));
    }

    #[test]
    fn the_sung_line_takes_no_room_without_timed_lyrics() {
        for lyrics in [None, Some(Lyrics::default()), Some(Lyrics { word_times: Vec::new(), plain: "Alpha\nBeta".into(), synced: vec![] })] {
            let mut test = sung();
            test.app.lyrics_view.clear();
            test.app.lyrics = lyrics;
            assert_eq!(line_at(&mut test, 100.0), (0.0, None));
        }
        let mut test = sung();
        test.app.current = None;
        assert_eq!(line_at(&mut test, 100.0), (0.0, None));
    }

    #[test]
    fn the_sung_line_is_there_only_while_it_is_sung() {
        let mut test = sung();
        let (height, line) = line_at(&mut test, 100.0);
        assert!((20.0..30.0).contains(&height), "{height}");
        assert_eq!(line, Some("Beta"));
        assert_eq!(line_at(&mut test, 5.0), (0.0, None), "before the first line");
        assert_eq!(line_at(&mut test, 30.0), (height, Some("Alpha")));
        assert_eq!(line_at(&mut test, 155.0), (0.0, None), "nobody sings");
        assert_eq!(line_at(&mut test, 190.0), (height, Some("Gamma")));
        play(&mut test, 3);
        assert_eq!(line_at(&mut test, 100.0), (0.0, None), "the lines are of the song before");
    }

    #[test]
    fn the_lyrics_of_a_song_are_asked_for_once() {
        let mut test = sung();
        for _ in 0..5 {
            test.frame(vec![]);
        }
        play(&mut test, 3);
        for _ in 0..5 {
            test.frame(vec![]);
        }
        let asked = std::iter::from_fn(|| test.commands.try_recv().ok()).filter_map(|cmd| match cmd {
            Cmd::LoadTrackInfo { track_id } => Some(track_id),
            _ => None,
        });
        assert_eq!(asked.collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn a_long_line_in_a_row_of_its_own_height_asks_for_two() {
        let words = "word ".repeat(400);
        let mut test = sung();
        test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: vec![(0.0, words.clone())] });
        let line = only(&test.frame(vec![]), words.trim());
        assert_eq!((line.height() / 20.0).round() as usize, 2, "{line:?}");
        assert!(test.app.rects.settings.unwrap().top() < 60.0);
    }

    #[test]
    fn a_long_line_gets_as_many_rows_as_there_is_room_for() {
        let words = "word ".repeat(80);
        for (rows, height) in [(1, 30), (2, 60), (3, 200)] {
            let mut test = themed(&format!("columns = [\"1fr\"]\nrows = [\"{height}\", \"44\", \"1fr\", \"88\"]\nrow_gap = 0\nlayout = \"\"\"\nlyrics\nsettings\ncontent\ncontrols\n\"\"\"\n[main.lyrics]\nstyle = \"line\"\nsize = 20\nalign = \"center\""));
            test.app.lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: vec![(0.0, words.clone())] });
            let drawn = test.frame(vec![]);
            let line = only(&drawn, words.trim());
            assert!(line.left() >= 0.0 && line.right() <= WINDOW.x && line.bottom() <= height as f32, "{line:?}");
            assert!((line.center().x - WINDOW.x / 2.0).abs() < 40.0, "{line:?}");
            assert_eq!((line.height() / 20.0).round() as usize, rows, "{line:?} in {height}");
        }
    }

    #[test]
    fn lyrics_with_impossible_times_are_shown_all_the_same() {
        const ODD: [f64; 7] = [f64::INFINITY, f64::NEG_INFINITY, f64::NAN, f64::MAX, 1e21, -1.0, 90_000.0];
        for odd in ODD {
            let lyrics = Some(Lyrics { word_times: Vec::new(), plain: String::new(), synced: vec![(20.0, "Alpha".into()), (odd, "Odd".into())] });
            let mut line = sung();
            line.app.lyrics = lyrics.clone();
            let drawn = line.frame(vec![]);
            assert!(drawn.contains("Alpha") || drawn.contains("Odd"), "{odd}");

            let mut column = glass();
            column.app.now_open = true;
            column.app.info_for = Some(2);
            column.app.lyrics = lyrics;
            column.frame(vec![]);
            let drawn = column.frame(vec![]);
            assert!(drawn.contains("Alpha"), "{odd}");
            // A click on a line goes to its time, and the media keys are told of it.
            if let Some(place) = drawn.texts("Odd").first() {
                column.click(place.center());
                let position = column.app.position;
                assert!(std::time::Duration::try_from_secs_f64(position.max(0.0)).is_ok(), "{odd}: at {position}");
            }
        }
    }

    #[test]
    fn lyrics_without_a_possible_time_are_shown_as_plain_text() {
        for odd in [f64::INFINITY, f64::NAN, 1e21, 90_000.0] {
            for (plain, shown) in [("Plain words\nand more", "Plain words"), ("", "No lyrics available for this track.")] {
                let lyrics = Some(Lyrics { word_times: Vec::new(), plain: plain.into(), synced: vec![(odd, "Alpha".into()), (odd, "Beta".into())] });
                let mut column = glass();
                column.app.now_open = true;
                column.app.info_for = Some(2);
                column.app.lyrics = lyrics.clone();
                column.frame(vec![]);
                let drawn = column.frame(vec![]);
                assert_eq!(drawn.texts(shown).len(), 1, "{odd}, \"{plain}\"");
                assert!(!drawn.contains("Alpha"), "{odd}");

                let mut line = sung();
                line.app.lyrics = lyrics;
                assert_eq!(line_at(&mut line, 100.0), (0.0, None), "{odd}");
            }
        }
    }

    #[test]
    fn the_sung_line_draws_again_when_the_next_one_starts() {
        // Every 150 ms the app draws anyway while a song plays.
        let mut test = sung();
        for _ in 0..20 {
            test.frame(vec![]);
        }
        let mut repaint = |position: f64, playing: bool| {
            test.app.position = position;
            test.app.playing = playing;
            test.frame(vec![]).repaint.as_secs_f32()
        };
        let is_about = |wanted: f32, delay: f32| (delay - wanted).abs() < 0.001;
        let between = repaint(100.0, true);
        assert!(between > 0.1, "{between}");
        assert!(is_about(0.05, repaint(149.95, true)));
        assert!(repaint(150.01, true) > 0.1, "the next one has started");
        assert!(is_about(0.06, repaint(19.94, true)), "before the first line");
        assert!(repaint(149.95, false) > 0.1, "paused");
    }

    fn answer(test: &mut TestApp, synced: &[(f64, &str)], plain: &str) {
        let lyrics = Lyrics { word_times: Vec::new(), plain: plain.into(), synced: synced.iter().map(|(at, line)| (*at, (*line).into())).collect() };
        test.events.send(Ev::Lyrics { track_id: 2, lyrics: Some(lyrics) }).unwrap();
        test.frame(vec![]);
        test.frame(vec![]);
    }

    #[test]
    fn lyrics_without_times_leave_nothing_of_the_timed_ones_before() {
        let mut test = sung();
        test.app.position = 100.0;
        answer(&mut test, &[(0.0, "Alpha"), (99.0, "Beta")], "");
        assert_eq!(test.app.lyrics_view.lines.len(), 2);
        assert!(test.app.lyrics_view.letters.contains('B'));
        answer(&mut test, &[], "Only words");
        assert!(test.app.lyrics_view.lines.is_empty() && test.app.lyrics_view.letters.is_empty());
        answer(&mut test, &[(0.0, "Gamma")], "");
        assert_eq!(test.app.lyrics_view.lines[0].words, ["Gamma"]);
    }

    #[test]
    fn a_second_answer_reaches_the_drawer_and_the_view_behind_it() {
        let mut test = detailed("layout = \"lyrics\"\n");
        test.app.open_drawer(super::super::Drawer::Text);
        let first = |view: &crate::lyrics::View| view.lines.first().map(|line| line.words.join(" "));
        for line in ["One", "Two"] {
            answer(&mut test, &[(0.0, line), (150.0, "Later")], "");
            let views = [&test.app.lyrics_view, &test.app.drawer_lyrics].map(first);
            assert_eq!(views, [Some(line.to_owned()), Some(line.to_owned())]);
        }
        answer(&mut test, &[], "Only words");
        assert_eq!([&test.app.lyrics_view, &test.app.drawer_lyrics].map(first), [None, None]);
        assert_eq!(test.frame(vec![]).texts("Only words").len(), 2);
    }

    #[test]
    fn what_was_heard_is_kept_for_the_song() {
        let mut test = TestApp::new(WINDOW);
        assert!(test.app.queue.iter().all(|track| track.id != 7), "a song can be ready before it is in the queue");
        test.app.audio = Audio::that_says(AudioEv::Envelope { track_id: 7, from: 0.0, values: vec![9; 100] });
        test.frame(vec![]);
        let level = |test: &mut TestApp, from, to| test.app.envelopes.get(7).and_then(|envelope| envelope.level(from, to));
        assert!(level(&mut test, 0.0, 0.01).is_some() && level(&mut test, 0.99, 1.0).is_some() && level(&mut test, 1.0, 2.0).is_none());
        assert!(test.app.envelopes.get(2).is_none());
    }

    #[test]
    fn the_app_draws_where_nothing_fits() {
        for window in [vec2(300.0, 60.0), Vec2::ZERO] {
            open(TestApp::new(window));
        }
    }
}
