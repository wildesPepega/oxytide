//! The song that plays, and the buttons for it.

use eframe::egui::{self, Color32, Rect, RichText, Vec2, WidgetText};

use super::more::{ButtonRow, LEAST_SLIDER};
use super::{corner, family, points, text_size, Drawer, Want, SPILL};
use crate::app::settings_view::khz;
use crate::app::{artist_links, paint_cover_r, title_link, App, COVER_NOW};
use crate::config::RepeatMode;
use crate::model::format_duration;
use crate::presence::quality_label;
use crate::theme::look;
use crate::theme::parts::{Button, ControlsStyle, Note, Piece, TextSize};
use crate::transition::TransitionMode;
use crate::ui::{self, icon_button, icons, play_button, pointer_on_hover, thin_slider, Icon};

pub const TITLE: f32 = 15.0;
pub const ARTIST: f32 = 13.0;
pub const STATUS: f32 = 10.5;
pub const TIME: f32 = 11.5;
pub const SPEAKER: f32 = 18.0;
pub const HEART: f32 = 18.0;
const SPEAKER_GAP: f32 = 6.0;

/// The mouse button went down on an area with `drag = "seek"`.
pub struct SeekDrag {
    pub(super) area: egui::Id,
    /// Where, from the left.
    grabbed: f32,
    /// The place in the song when the mouse began to move.
    pub(super) from: Option<f64>,
}

/// Where a drag begins in the song.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Grab {
    /// The song moves from where it is.
    Along,
    /// The song goes to the place under the pointer.
    Here,
}

impl App {
    /// `opens`: the pointer is where a click opens the detail view.
    pub(super) fn piece_cover(&mut self, ui: &mut egui::Ui, piece: &Piece, effects: bool, opens: bool) {
        let cover_rect = ui.max_rect();
        self.load_cover(cover_rect);
        // there is one plate in space: of several covers with effects the first gets it
        match self.current.as_ref().filter(|_| effects && !self.rects.effects).cloned() {
            Some(track) => {
                self.rects.effects = true;
                self.cover_with_effects(ui, piece, &track);
            }
            None => self.flat_cover(ui, piece),
        }
        if opens {
            ui.painter().rect_filled(cover_rect, corner(piece.style.radius), Color32::from_black_alpha(130));
            ui::paint_icon(
                ui.painter(),
                cover_rect.center(),
                icons::ARROWS_OUT_SIMPLE,
                22.0,
                Color32::WHITE,
                egui::FontFamily::Proportional,
            );
        }
    }

    /// What a cover of this size needs, for the song that plays and the next one.
    pub(super) fn load_cover(&mut self, cover: Rect) {
        let size = picture_size(cover);
        self.main_has_large_cover |= !self.draws_detail() && size != COVER_NOW;
        if let Some(url) = self.current.as_ref().and_then(|t| t.cover_url(size)) {
            self.request_cover(&url);
        }
    }

    fn flat_cover(&mut self, ui: &egui::Ui, piece: &Piece) {
        let cover_rect = ui.max_rect();
        // the old cover stays until the new one is loaded: no empty square in between
        let cover_url = self.current.as_ref().and_then(|t| t.cover_url(picture_size(cover_rect)));
        let small = self.current.as_ref().and_then(|t| t.cover_url(COVER_NOW));
        if cover_url.is_none() {
            self.shown_covers.remove(&ui.id());
        } else if let Some(u) = [cover_url, small].into_iter().flatten().find(|u| self.textures.contains_key(u)) {
            self.shown_covers.insert(ui.id(), u);
        }
        let shown = self.shown_covers.get(&ui.id()).map(String::as_str);
        paint_cover_r(ui, &self.textures, shown, cover_rect, corner(piece.style.radius));
    }

    pub(super) fn title(&self) -> String {
        if let Some(pointed) = &self.pointed {
            return pointed.title.clone();
        }
        self.current.as_ref().map_or_else(|| "Nothing playing".to_string(), |t| t.title.clone())
    }

    pub(super) fn title_text(&self, ui: &egui::Ui, piece: &Piece) -> WidgetText {
        self.styled(ui, self.title(), piece, None)
    }

    pub(super) fn piece_title(&mut self, ui: &mut egui::Ui, piece: &Piece, has_seek_line: bool) {
        let title = self.title_text(ui, piece);
        let track = self.current.as_ref().filter(|_| self.pointed.is_none());
        // The line below so large a title would look like a second seek line.
        let underlines = !(has_seek_line && is_fitted(piece));
        let (link, album) = title_link(ui, title, track, underlines);
        self.wants.extend(album.map(Want::Album));
        self.song_menu(&link);
    }

    fn artist_text(&self, ui: &egui::Ui, piece: &Piece, name: &str) -> WidgetText {
        self.styled(ui, name.to_owned(), piece, Some(look().text_dim))
    }

    /// The names, and the commas between them.
    pub(super) fn artist_parts(&self) -> Vec<String> {
        if let Some(pointed) = &self.pointed {
            return Vec::from_iter((!pointed.note.is_empty()).then(|| pointed.note.clone()));
        }
        let artists = self.current.as_ref().map(crate::model::Track::artist_list).unwrap_or_default();
        let commas = artists.iter().skip(1).map(|_| ", ".to_string());
        artists.iter().map(|artist| artist.name.clone()).chain(commas).collect()
    }

    pub(super) fn artist_size(&self, ui: &egui::Ui, piece: &Piece) -> Vec2 {
        if self.current.is_none() && self.pointed.is_none() {
            return Vec2::ZERO;
        }
        self.artist_parts().iter().map(|text| text_size(ui, self.artist_text(ui, piece, text), f32::INFINITY)).fold(
            egui::vec2(0.0, if is_fitted(piece) { 0.0 } else { 30.0 }),
            |all, one| egui::vec2(all.x + one.x, all.y.max(one.y)),
        )
    }

    pub(super) fn piece_artist(&mut self, ui: &mut egui::Ui, piece: &Piece) {
        ui.spacing_mut().interact_size.y = self.artist_size(ui, piece).y.min(ui.max_rect().height());
        if let Some(pointed) = &self.pointed {
            let note = self.artist_text(ui, piece, &pointed.note);
            ui.horizontal(|ui| ui.add(egui::Label::new(note).truncate()));
        } else if let Some(track) = &self.current {
            let artist = artist_links(ui, &track.artist_list(), self.front.is_some(), true, |ui, name| self.artist_text(ui, piece, name));
            self.wants.extend(artist.map(Want::Artist));
        }
    }

    /// Whether the jam is in it, and what `show` picks, in that order.
    pub(super) fn status(&self, show: &[Note]) -> Option<(bool, String)> {
        let jam = self.jam_people().filter(|_| show.contains(&Note::Jam));
        let notes = show.iter().filter_map(|note| match note {
            Note::Rate => self.now_signal.as_ref().filter(|_| self.current.is_some()).map(|signal| {
                let song = khz(signal.rate);
                if signal.out_rate == signal.rate { song } else { format!("{song} → {}", khz(signal.out_rate)) }
            }),
            Note::Quality => {
                let quality = quality_label(&self.now_quality);
                (self.current.is_some() && !quality.is_empty()).then(|| quality.to_uppercase())
            }
            // A jam plays without one.
            Note::Crossfade => match self.transition().mode {
                TransitionMode::Crossfade if !self.in_jam() => Some(format!("CROSSFADE {:.1} s", self.cfg.crossfade_secs)),
                TransitionMode::Mix if !self.in_jam() => Some("MIX".into()),
                _ => None,
            },
            Note::Jam => jam.map(|n| format!("{}  JAM · {n} LISTENING", icons::USERS_THREE)),
        });
        let notes: Vec<String> = notes.collect();
        (!notes.is_empty()).then(|| (jam.is_some(), notes.join("  ·  ")))
    }

    pub(super) fn status_text(&self, ui: &egui::Ui, piece: &Piece, show: &[Note]) -> Option<(bool, WidgetText)> {
        self.status(show).map(|(jam, text)| (jam, self.styled(ui, text, piece, Some(look().accent))))
    }

    pub(super) fn piece_status(&mut self, ui: &mut egui::Ui, piece: &Piece, show: &[Note]) {
        match self.status_text(ui, piece, show) {
            Some((true, text)) => {
                let jam = ui.add(egui::Label::new(text).sense(egui::Sense::click()).truncate());
                pointer_on_hover(&jam);
                if jam.on_hover_text("Open the jam").clicked() {
                    self.wants.push(Want::Jam);
                }
            }
            Some((false, text)) => {
                ui.add(egui::Label::new(text).truncate());
            }
            None => {}
        }
    }

    /// The place in the song, and how long it is if that is known.
    pub(super) fn time(&self) -> Option<String> {
        self.current.as_ref()?;
        let at = format_duration(self.shown_position());
        Some(if self.duration > 0.0 { format!("{at} / {}", format_duration(self.duration)) } else { at })
    }

    /// As much of it as `width` has room for: half a number would say nothing. With it comes the size that it
    /// has at most while the digits change, because it must not come and go with them.
    fn time_in(&self, ui: &egui::Ui, piece: &Piece, width: f32) -> Option<(WidgetText, Vec2)> {
        let all = self.time()?;
        let font = egui::FontId::new(points(piece), family(piece.font()));
        let widest = ui.fonts(|fonts| ('0'..='9').max_by(|a, b| fonts.glyph_width(&font, *a).total_cmp(&fonts.glyph_width(&font, *b))));
        let styled = |time: String| self.styled(ui, time, piece, Some(look().text_dim));
        let size = |time: String| text_size(ui, styled(time), f32::INFINITY);
        [all, format_duration(self.shown_position())].into_iter().find_map(|time| {
            let with_widest = time.chars().map(|c| widest.filter(|_| c.is_ascii_digit()).unwrap_or(c)).collect();
            let most = size(with_widest).max(size(time.clone()));
            (most.x <= width).then(|| (styled(time), most))
        })
    }

    pub(super) fn time_text(&self, ui: &egui::Ui, piece: &Piece, width: f32) -> Option<WidgetText> {
        self.time_in(ui, piece, width).map(|(text, _)| text)
    }

    pub(super) fn time_size(&self, ui: &egui::Ui, piece: &Piece, width: f32) -> Option<Vec2> {
        self.time_in(ui, piece, width).map(|(_, size)| size)
    }

    pub(super) fn piece_time(&mut self, ui: &mut egui::Ui, piece: &Piece, width: f32) {
        if let Some(text) = self.time_text(ui, piece, width) {
            ui.add(egui::Label::new(text).extend());
        }
    }

    fn speaker_icon(&self) -> &'static str {
        match self.cfg.volume {
            v if v <= 0.0 => icons::SPEAKER_X,
            v if v < 0.5 => icons::SPEAKER_LOW,
            _ => icons::SPEAKER_HIGH,
        }
    }

    fn speaker(&self) -> RichText {
        RichText::new(self.speaker_icon()).size(SPEAKER).color(look().text_dim)
    }

    fn speaker_width(&self, ui: &egui::Ui) -> f32 {
        text_size(ui, self.speaker().into(), f32::INFINITY).x
    }

    /// As the panel, the drawer or the level of the covers.
    pub(in crate::app) fn queue_is_open(&self) -> bool {
        let is_level = self.has_queue_level() && self.is_on_queue_level();
        is_level || if self.queue_is_in_drawer() { self.drawer == Some(Drawer::Queue) } else { self.queue_open }
    }

    pub(super) fn plays_liked(&self) -> bool {
        self.current.as_ref().is_some_and(|track| self.liked_ids.contains(&track.id))
    }

    /// All buttons with the room between them, but without the slider of the volume.
    fn buttons_width(&self, ui: &egui::Ui, buttons: &[Button], style: ControlsStyle) -> f32 {
        let own = buttons.iter().map(|button| match (style, button) {
            (ControlsStyle::Plain, _) => ui::PLAIN_BUTTON,
            (ControlsStyle::Round, Button::Play) => ui::PLAY_BUTTON,
            (ControlsStyle::Round, Button::Like) => 26.0,
            (ControlsStyle::Round, Button::Volume) => self.speaker_width(ui) + SPEAKER_GAP,
            (ControlsStyle::Round, _) => ui::ICON_BUTTON,
        });
        own.sum::<f32>() + buttons.windows(2).map(|pair| gap(style, pair[0], pair[1])).sum::<f32>()
    }

    /// The same with the "…" button, from the first thing that can be seen to the last.
    pub(super) fn row_width(&self, ui: &egui::Ui, row: &ButtonRow) -> f32 {
        let menu = if row.has_menu { row.menu_gap() + side(row.style) } else { 0.0 };
        self.buttons_width(ui, &row.shown, row.style) + menu - overhang(row.style) - overhang_right(row)
    }

    pub(super) fn controls_size(&self, ui: &egui::Ui, name: &str, buttons: &[Button], style: ControlsStyle, room: f32) -> Vec2 {
        let row = self.button_row(ui, name, buttons, style, room);
        let width = self.row_width(ui, &row);
        if !row.shown.contains(&Button::Volume) {
            return egui::vec2(width, ui::PLAY_BUTTON);
        }
        let slider = match style {
            // How wide the speaker is depends on the interface size, how long the slider is does not.
            // 18 points stay free, so that the buttons do not reach the ones beside them.
            ControlsStyle::Round => (room - (width - self.speaker_width(ui) + SPEAKER) - 18.0).clamp(LEAST_SLIDER, 120.0),
            ControlsStyle::Plain => (room - width).clamp(LEAST_SLIDER, 100.0),
        };
        egui::vec2(width + slider, ui::PLAY_BUTTON)
    }

    pub(super) fn piece_controls(&mut self, ui: &mut egui::Ui, name: &str, buttons: &[Button], style: ControlsStyle) {
        let row = self.button_row(ui, name, buttons, style, ui.max_rect().width());
        let flat_button = |ui: &mut egui::Ui, icon: Icon, is_on: bool| match style {
            ControlsStyle::Round => icon_button(ui, icon, is_on),
            ControlsStyle::Plain => ui::plain_button(ui, icon.glyph(), is_on),
        };
        let slider_w = (ui.max_rect().width() - self.row_width(ui, &row)).max(LEAST_SLIDER);
        let from_right = ui.layout().prefer_right_to_left();
        let mut area = ui.max_rect();
        area.min.x -= overhang(style);
        area.max.x += overhang_right(&row);
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(area));
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut buttons = row.shown.clone();
        if from_right {
            buttons.reverse();
            if row.has_menu {
                self.more_button(ui, name, &row);
                ui.add_space(row.menu_gap());
            }
        }
        for (i, button) in buttons.iter().enumerate() {
            if i > 0 {
                ui.add_space(gap(style, buttons[i - 1], *button));
            }
            match button {
                Button::Shuffle => {
                    let shuffle_on = self.shuffle_on();
                    if flat_button(ui, Icon::Shuffle, shuffle_on).on_hover_text(format!("{} (S)", shuffle_tip(shuffle_on))).clicked() {
                        self.wants.push(Want::Shuffle);
                    }
                }
                Button::Previous => {
                    if flat_button(ui, Icon::Prev, false)
                        .on_hover_text(format!("Previous (Ctrl + {})", icons::ARROW_LEFT))
                        .clicked()
                    {
                        self.wants.push(Want::Previous);
                    }
                }
                Button::Play => {
                    let play_tip = if self.playing { "Pause (Space)" } else { "Play (Space)" };
                    let play = match style {
                        ControlsStyle::Round => play_button(ui, self.playing),
                        ControlsStyle::Plain => ui::plain_button(ui, if self.playing { icons::PAUSE } else { icons::PLAY }, false),
                    };
                    if play.on_hover_text(play_tip).clicked() {
                        self.wants.push(Want::Play);
                    }
                }
                Button::Next => {
                    if flat_button(ui, Icon::Next, false)
                        .on_hover_text(format!("Next (Ctrl + {})", icons::ARROW_RIGHT))
                        .clicked()
                    {
                        self.wants.push(Want::Next);
                    }
                }
                Button::Repeat => {
                    let repeat = self.repeat_mode();
                    let icon = Icon::Repeat(repeat == RepeatMode::One);
                    if flat_button(ui, icon, repeat != RepeatMode::Off).on_hover_text(format!("{} (R)", repeat_tip(repeat))).clicked() {
                        self.wants.push(Want::Repeat);
                    }
                }
                Button::Like => {
                    let cur_id = self.current.as_ref().map(|t| t.id);
                    let liked = self.plays_liked();
                    let heart = match style {
                        ControlsStyle::Round => ui::heart_button(ui, liked, HEART, cur_id.is_some()),
                        ControlsStyle::Plain => ui.add_enabled_ui(cur_id.is_some(), |ui| ui::plain_button(ui, icons::HEART, liked)).inner,
                    };
                    let tip = if liked { "Remove from liked songs (L)" } else { "Like (L)" };
                    if heart.on_hover_text(tip).clicked() {
                        self.wants.extend(cur_id.map(|id| Want::Like(id, !liked)));
                    }
                }
                Button::Volume if from_right => {
                    self.volume_slider(ui, slider_w, true);
                    self.speaker_button(ui, style, from_right);
                }
                Button::Volume => {
                    self.speaker_button(ui, style, from_right);
                    self.volume_slider(ui, slider_w, true);
                }
                Button::Queue => {
                    let resp = flat_button(ui, Icon::Queue, self.queue_is_open()).on_hover_text("Queue (Q)");
                    if resp.clicked() {
                        self.wants.push(self.queue_want(&resp));
                        self.drawer_button = Some(resp.rect);
                    }
                }
                Button::Detail => {
                    let (icon, tip) = if self.draws_detail() { (Icon::Shrink, "Minimize (Esc)") } else { (Icon::Grow, "Full-screen player (F)") };
                    let button = ui.add_enabled_ui(self.current.is_some(), |ui| flat_button(ui, icon, false)).inner;
                    if button.on_hover_text(tip).clicked() {
                        self.wants.push(Want::Detail);
                    }
                }
            }
        }
        if row.has_menu && !from_right {
            ui.add_space(row.menu_gap());
            self.more_button(ui, name, &row);
        }
    }

    /// With the room between it and the slider.
    fn speaker_button(&mut self, ui: &mut egui::Ui, style: ControlsStyle, from_right: bool) {
        if style == ControlsStyle::Plain {
            let speaker = ui::plain_button(ui, self.speaker_icon(), false);
            return self.mute_with(speaker);
        }
        if from_right {
            ui.add_space(SPEAKER_GAP);
        }
        self.mute_button(ui);
        if !from_right {
            ui.add_space(SPEAKER_GAP);
        }
    }

    pub(super) fn mute_button(&mut self, ui: &mut egui::Ui) {
        let speaker = ui.add(egui::Label::new(self.speaker()).sense(egui::Sense::click()));
        pointer_on_hover(&speaker);
        self.mute_with(speaker);
    }

    fn mute_with(&mut self, speaker: egui::Response) {
        let mute_tip = if self.cfg.volume <= 0.0 { "Unmute (M)" } else { "Mute (M)" };
        if speaker.on_hover_text(mute_tip).clicked() {
            self.wants.push(Want::Mute);
        }
    }

    /// `takes_wheel`: the mouse wheel over the slider changes the volume too.
    pub(super) fn volume_slider(&mut self, ui: &mut egui::Ui, slider_w: f32, takes_wheel: bool) {
        let mut vol = self.cfg.volume;
        let slider = thin_slider(ui, &mut vol, slider_w)
            .on_hover_text(format!("{} %", (self.cfg.volume * 100.0).round() as i32));
        if slider.changed() {
            self.wants.push(Want::Volume(vol));
        }
        if takes_wheel && slider.hovered() {
            let dy = ui.input(|i| i.raw_scroll_delta.y);
            if dy != 0.0 {
                self.wants.push(Want::Volume((vol + dy.signum() * 0.03).clamp(0.0, 1.0)));
            }
        }
    }

    /// Where a drag would let the song go on, or else where it is.
    pub(super) fn shown_position(&self) -> f64 {
        if self.scrubbing { self.scrub } else { self.position }
    }

    pub(super) fn start_scrub(&mut self) {
        self.scrubbing = true;
        self.scrub_song = self.current.as_ref().map(|track| track.id);
    }

    pub(super) fn seek_to_scrub(&mut self) {
        self.scrubbing = false;
        self.seek(self.scrub.clamp(0.0, self.duration.max(0.0)));
    }

    /// A place in the song before means nothing in the next one.
    pub(super) fn forget_scrub_of_another_song(&mut self) {
        let is_over = self.scrub_song != self.current.as_ref().map(|track| track.id);
        if self.scrubbing && is_over || self.seek_drag.is_some() && !self.can_seek() {
            self.scrubbing = false;
            self.seek_drag = None;
        }
    }

    pub(super) fn can_seek(&self) -> bool {
        let has_song = if self.in_jam() { self.jam_current().is_some() } else { self.current.is_some() };
        has_song && !self.finished && self.duration > 0.0
    }

    /// Dragging the whole width of the window goes through the whole song.
    pub(super) fn drag_seek(&mut self, ui: &egui::Ui, area: &egui::Response, grab: Grab) {
        let (pressed, let_go, pointer) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_released(), i.pointer.interact_pos()));
        let slack = ui.ctx().options(|options| options.input_options.max_click_dist);
        let starts = || ui.ctx().viewport(|view| starts_seek(view.hits.click.as_ref(), view.hits.drag.as_ref(), area.id, &self.song_links));
        if pressed && self.can_seek() && starts() {
            self.seek_drag = pointer.map(|pos| SeekDrag { area: area.id, grabbed: pos.x, from: None });
        }
        // A long touch opens the menu.
        if grab == Grab::Here && area.secondary_clicked() {
            self.seek_drag = None;
        }
        let Some(drag) = self.seek_drag.as_mut().filter(|drag| drag.area == area.id) else { return };
        let moved = pointer.map_or(0.0, |pos| pos.x - drag.grabbed);
        let starts = drag.from.is_none() && area.dragged_by(egui::PointerButton::Primary) && (grab == Grab::Here || moved.abs() > slack);
        let screen = ui.ctx().screen_rect();
        if starts {
            drag.from = Some(match grab {
                Grab::Along => self.position,
                Grab::Here => time_at(drag.grabbed, screen, self.duration),
            });
        }
        if let Some(from) = drag.from {
            let share = f64::from(moved / screen.width());
            self.scrub = (from + share * self.duration).clamp(0.0, self.duration);
        }
        // Without a frame in between, egui sees neither a click nor a drag in a long press.
        if grab == Grab::Here && let_go && drag.from.is_none() && !area.clicked() {
            self.scrub = time_at(drag.grabbed + moved, screen, self.duration);
            self.seek_drag = None;
            return self.seek_to_scrub();
        }
        if starts {
            self.start_scrub();
        }
        if area.drag_stopped() {
            self.seek_drag = None;
            // Escape ends a drag as well.
            if self.scrubbing && let_go {
                self.seek_to_scrub();
            }
            self.scrubbing = false;
        }
    }

    pub(super) fn piece_seek(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = 8.0;
        let time_w = 40.0;
        let shown = self.shown_position();
        let time = |ui: &mut egui::Ui, secs: f64, align: egui::Align| {
            ui.allocate_ui_with_layout(egui::vec2(time_w, 20.0), egui::Layout::left_to_right(egui::Align::Center).with_main_align(align), |ui| {
                ui.label(RichText::new(format_duration(secs)).size(TIME).color(look().text_dim));
            });
        };
        time(ui, shown, egui::Align::Max);
        let width = (ui.available_width() - time_w - 8.0).max(60.0);
        let mut t = if self.duration > 0.0 { (shown / self.duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let resp = thin_slider(ui, &mut t, width);
        if resp.drag_started() {
            self.start_scrub();
        }
        if resp.changed() {
            self.scrub = f64::from(t) * self.duration;
        }
        if resp.drag_stopped() && self.scrubbing || resp.clicked() {
            self.seek_to_scrub();
        }
        time(ui, self.duration, egui::Align::Min);
    }
}

/// The place in the song of this `x`, where the width of the window is the whole song.
pub(super) fn time_at(x: f32, screen: Rect, duration: f64) -> f64 {
    f64::from(x - screen.left()) / f64::from(screen.width()) * duration
}

/// Whether a press starts a seek in `area`. `click` and `drag` are egui's hits of this frame.
fn starts_seek(click: Option<&egui::WidgetRect>, drag: Option<&egui::WidgetRect>, area: egui::Id, links: &[Rect]) -> bool {
    let is_link = |hit: &egui::WidgetRect| links.iter().any(|link| link.expand(SPILL).contains_rect(hit.interact_rect));
    drag.is_some_and(|hit| hit.id == area) && click.is_some_and(|hit| hit.id == area || is_link(hit))
}

/// Which size of its picture a cover of this size on the screen shows.
pub fn picture_size(cover: Rect) -> u32 {
    if cover.width().round() <= 160.0 { COVER_NOW } else { 750 }
}

fn is_fitted(piece: &Piece) -> bool {
    matches!(piece.style.size, Some(TextSize::Fitted(_)))
}

pub fn shuffle_tip(is_on: bool) -> &'static str {
    if is_on { "Shuffle off" } else { "Shuffle on" }
}

pub fn repeat_tip(repeat: RepeatMode) -> &'static str {
    match repeat {
        RepeatMode::Off => "Repeat: off",
        RepeatMode::All => "Repeat: all",
        RepeatMode::One => "Repeat: this track",
    }
}

/// Of the "…" button and most others.
pub fn side(style: ControlsStyle) -> f32 {
    match style {
        ControlsStyle::Round => ui::ICON_BUTTON,
        ControlsStyle::Plain => ui::PLAIN_BUTTON,
    }
}

/// How far the first and the last button reach out of the room, so that their icons end where it does.
pub fn overhang(style: ControlsStyle) -> f32 {
    match style {
        ControlsStyle::Round => 0.0,
        ControlsStyle::Plain => (ui::PLAIN_BUTTON - ui::PLAIN_ICON) / 2.0,
    }
}

/// None if the row ends with the slider.
fn overhang_right(row: &ButtonRow) -> f32 {
    if row.shown.last() == Some(&Button::Volume) && !row.has_menu { 0.0 } else { overhang(row.style) }
}

/// The room between two neighbours.
pub fn gap(style: ControlsStyle, left: Button, right: Button) -> f32 {
    if style == ControlsStyle::Plain {
        return 0.0;
    }
    match (left, right) {
        (Button::Like, _) | (_, Button::Like) => 12.0,
        (Button::Volume, _) | (_, Button::Volume) => 8.0,
        _ => 10.0,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::sync::mpsc::Receiver;

    use eframe::egui::{self, pos2, vec2, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect};

    use super::super::tests::{flood, glass, only, place, themed, WINDOW};
    use super::super::Drawer;
    use super::{starts_seek, Note};
    use crate::app::test_app::{song, Drawn, TestApp};
    use crate::app::{App, Signal};
    use crate::audio::{Audio, AudioCmd};
    use crate::jam::room::{Entry, Play, Room};
    use crate::model::StreamInfo;
    use crate::net::{Cmd, Ev};
    use crate::theme::read::read;
    use crate::transition::TransitionMode;
    use crate::ui::{self, icons};

    /// What it is called, and how the app gets there.
    type State = (&'static str, fn(&mut App));

    /// In the bar of [`dragged`], where nothing else is.
    const EMPTY: Pos2 = pos2(1100.0, 840.0);
    /// A tenth of the window, and so of the song: 20 seconds.
    pub const TENTH: f32 = 144.0;

    fn dragged(keys: &str) -> TestApp {
        themed(&format!(
            "columns = [\"1fr\"]\nrows = [\"1fr\", \"88\", \"44\"]\nlayout = \"\"\"\ncontent\nbar\nsettings\n\"\"\"\n\
             [main.bar]\ncolumns = [\"300\", \"600\", \"1fr\"]\nrows = [\"1fr\"]\nlayout = \"title controls time\"\n{keys}\n\
             [main.controls]\nbuttons = [\"play\", \"volume\"]"
        ))
    }

    fn seeking() -> TestApp {
        dragged("drag = \"seek\"\nclick = \"detail\"")
    }

    pub fn button(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }
    }

    pub fn press(test: &mut TestApp, pos: Pos2) {
        test.frame(vec![Event::PointerMoved(pos)]);
        test.frame(vec![button(pos, PointerButton::Primary, true)]);
    }

    pub fn move_to(test: &mut TestApp, pos: Pos2) {
        test.frame(vec![Event::PointerMoved(pos)]);
        test.frame(vec![]);
    }

    pub fn let_go(test: &mut TestApp, pos: Pos2) {
        test.frame(vec![button(pos, PointerButton::Primary, false)]);
        test.frame(vec![]);
    }

    /// Drags from `from` to the right and says where the song is then.
    pub fn after_drag(test: &mut TestApp, from: Pos2, by: f32) -> f64 {
        press(test, from);
        move_to(test, from + vec2(by / 2.0, 0.0));
        move_to(test, from + vec2(by, 0.0));
        let_go(test, from + vec2(by, 0.0));
        assert!(!test.app.scrubbing);
        test.app.position.round()
    }

    #[test]
    fn dragging_seeks_when_the_mouse_is_let_go() {
        let mut test = seeking();
        press(&mut test, EMPTY);
        move_to(&mut test, EMPTY + vec2(TENTH, 0.0));
        only(&test.frame(vec![]), "2:00 / 3:20");
        assert_eq!(test.app.position, 100.0, "the button is still down");
        let back = EMPTY - vec2(TENTH - 1.0, 0.0);
        move_to(&mut test, back);
        only(&test.frame(vec![]), "1:20 / 3:20");
        let_go(&mut test, back);
        assert_eq!(test.app.position.round(), 80.0);
        assert!(!test.app.now_open, "a drag is not a click");
        only(&test.frame(vec![]), "1:20 / 3:20");
    }

    #[test]
    fn a_seek_while_a_song_loads_is_where_it_starts() {
        let mut test = seeking();
        let (audio, asked, _events) = Audio::watched();
        test.app.audio = audio;
        test.app.start_current(crate::app::elsewhere::By::Hand);
        assert_eq!(after_drag(&mut test, EMPTY, TENTH), 20.0);
        test.events.send(Ev::Stream { track_id: 2, info: StreamInfo::default(), preload: false }).unwrap();
        test.frame(vec![]);
        let starts: Vec<f64> = asked.try_iter().filter_map(|cmd| if let AudioCmd::Load { start_at, .. } = cmd { Some(start_at.round()) } else { None }).collect();
        assert_eq!(starts, [20.0]);
    }

    #[test]
    fn the_artist_is_in_the_middle_of_a_low_row_and_never_cut_off_in_a_high_one() {
        for (height, size) in [(20.0, 13), (24.0, 15), (60.0, 15), (100.0, 70)] {
            let mut test = themed(&format!("columns = [\"1fr\"]\nrows = [\"{height}\", \"44\", \"1fr\", \"88\"]\nrow_gap = 0\nlayout = \"\"\"\nartist\nsettings\ncontent\ncontrols\n\"\"\"\n[main.artist]\nsize = {size}\nvalign = \"center\""));
            let drawn = test.frame(vec![]);
            let middle = only(&drawn, "Artist 2").center().y;
            assert!((middle - height / 2.0).abs() <= 1.0, "{middle} in {height}");
            let clip = drawn.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Artist 2" => Some((s.clip_rect, t.visual_bounding_rect())),
                _ => None,
            });
            let (clip, letters) = clip.unwrap();
            assert!(clip.y_range().contains(letters.top()) && clip.y_range().contains(letters.bottom()), "{letters:?} is cut off by {clip:?}");
        }
    }

    #[test]
    fn a_dragged_element_seeks_like_a_dragged_group() {
        let mut test = themed("columns = [\"1fr\"]\nrows = [\"1fr\", \"88\", \"100\", \"44\"]\nrow_gap = 0\nlayout = \"\"\"\ncontent\ncontrols\ntime\nsettings\n\"\"\"\n[main.time]\ndrag = \"seek\"");
        assert_eq!(after_drag(&mut test, pos2(400.0, 810.0), TENTH), 120.0);
        assert_eq!(after_drag(&mut test, pos2(400.0, 740.0), TENTH), 120.0, "only in its own area");
    }

    #[test]
    fn a_drag_ends_at_the_ends_of_the_song() {
        assert_eq!(after_drag(&mut seeking(), pos2(1300.0, 840.0), -1290.0), 0.0);
        assert_eq!(after_drag(&mut seeking(), pos2(950.0, 840.0), 480.0), 167.0);
        let mut test = seeking();
        test.app.position = 190.0;
        assert_eq!(after_drag(&mut test, pos2(950.0, 840.0), 480.0), 200.0);

        let mut test = seeking();
        test.app.position = 190.0;
        press(&mut test, EMPTY);
        move_to(&mut test, EMPTY + vec2(2.0 * TENTH, 0.0));
        only(&test.frame(vec![]), "3:20 / 3:20");
    }

    #[test]
    fn a_press_without_a_movement_does_not_seek() {
        let mut test = seeking();
        press(&mut test, EMPTY);
        move_to(&mut test, EMPTY + vec2(3.0, 0.0));
        let_go(&mut test, EMPTY + vec2(3.0, 0.0));
        assert_eq!((test.app.position, test.app.now_open), (100.0, true), "a click");

        // Held for longer than a click, egui calls it a drag.
        let mut test = seeking();
        press(&mut test, EMPTY);
        for _ in 0..20 {
            test.frame(vec![]);
        }
        test.app.position = 103.0;
        assert!(!test.app.scrubbing);
        let_go(&mut test, EMPTY);
        assert_eq!((test.app.position, test.app.now_open), (103.0, false));
    }

    #[test]
    fn only_the_left_button_seeks_and_escape_ends_it() {
        let mut test = seeking();
        test.frame(vec![Event::PointerMoved(EMPTY)]);
        test.frame(vec![button(EMPTY, PointerButton::Secondary, true)]);
        move_to(&mut test, EMPTY + vec2(TENTH, 0.0));
        assert!(!test.app.scrubbing);
        test.frame(vec![button(EMPTY + vec2(TENTH, 0.0), PointerButton::Secondary, false)]);
        assert_eq!(test.app.position, 100.0);

        let mut test = seeking();
        press(&mut test, EMPTY);
        move_to(&mut test, EMPTY + vec2(TENTH, 0.0));
        assert!(test.app.scrubbing);
        test.frame(vec![Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        test.frame(vec![]);
        assert!(!test.app.scrubbing);
        move_to(&mut test, EMPTY + vec2(2.0 * TENTH, 0.0));
        let_go(&mut test, EMPTY + vec2(2.0 * TENTH, 0.0));
        assert_eq!(test.app.position, 100.0);
    }

    #[test]
    fn a_link_inside_a_dragged_group_still_works() {
        let mut test = seeking();
        let title = only(&test.frame(vec![]), "Song 2").center();
        test.click(title);
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.title.as_str()), Some("Album 2"));
        assert!(!test.app.now_open);

        let drawn = seeking().frame(vec![]);
        let [play, speaker] = [icons::PAUSE, icons::SPEAKER_HIGH].map(|icon| only(&drawn, icon).center());
        for (from, there) in [(title, 120.0), (play, 100.0), (speaker, 100.0)] {
            assert_eq!(after_drag(&mut seeking(), from, TENTH), there, "from {from:?}");
        }

        let mut test = seeking();
        test.app.cfg.volume = 0.2;
        let slider = speaker + vec2(30.0, 0.0);
        assert_eq!(after_drag(&mut test, slider, 60.0), 100.0);
        assert!(test.app.cfg.volume > 0.4, "{}", test.app.cfg.volume);
        assert_eq!(after_drag(&mut test, EMPTY, TENTH), 120.0, "and beside them it is dragged");
    }

    fn hit(id: &str, rect: Rect) -> egui::WidgetRect {
        egui::WidgetRect { id: egui::Id::new(id), layer_id: egui::LayerId::background(), rect, interact_rect: rect, sense: egui::Sense::click(), enabled: true }
    }

    #[test]
    fn a_press_starts_a_seek_on_the_area_and_on_links_only() {
        let link = Rect::from_min_size(pos2(100.0, 100.0), vec2(200.0, 50.0));
        let area = hit("area", Rect::from_min_size(Pos2::ZERO, vec2(900.0, 300.0)));
        let inside = hit("title", link.shrink(5.0));
        let beside = hit("button", link.translate(vec2(150.0, 0.0)));
        let starts = |click, drag| starts_seek(click, drag, area.id, &[link]);
        assert!(starts(Some(&area), Some(&area)));
        assert!(starts(Some(&inside), Some(&area)));
        assert!(!starts(Some(&beside), Some(&area)));
        assert!(!starts(Some(&inside), Some(&beside)));
        assert!(!starts(Some(&area), Some(&beside)));
        assert!(!starts(None, Some(&area)));
        assert!(!starts(Some(&area), None));
        assert!(!starts_seek(Some(&inside), Some(&area), area.id, &[]));
    }

    /// Flood, and what the player is asked.
    pub fn watched_flood() -> (TestApp, Receiver<AudioCmd>) {
        let mut test = flood(WINDOW);
        let (audio, asked, _events) = Audio::watched();
        test.app.audio = audio;
        (test, asked)
    }

    pub fn seeks(asked: &Receiver<AudioCmd>) -> Vec<f64> {
        asked.try_iter().filter_map(|cmd| if let AudioCmd::Seek(to) = cmd { Some(to.round()) } else { None }).collect()
    }

    /// The page, the list and the artist that are open on it, and whether the detail view is open.
    fn page(test: &TestApp) -> (u8, Option<String>, Option<u64>, bool) {
        let app = &test.app;
        (app.view as u8, app.open_playlist.as_ref().map(|open| open.title.clone()), app.current_artist, app.now_open)
    }

    #[test]
    fn a_drag_that_starts_on_the_title_seeks() {
        let (mut test, asked) = watched_flood();
        let title = only(&test.frame(vec![]), "Song 2").center();
        let before = page(&test);
        press(&mut test, title);
        move_to(&mut test, title + vec2(TENTH, 0.0));
        assert!(test.app.scrubbing && seeks(&asked).is_empty());
        let_go(&mut test, title + vec2(TENTH, 0.0));
        assert_eq!((seeks(&asked), page(&test)), (vec![120.0], before));
    }

    #[test]
    fn a_click_on_the_title_still_opens_the_album() {
        let (mut test, asked) = watched_flood();
        let title = only(&test.frame(vec![]), "Song 2").center();
        test.click(title);
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.title.as_str()), Some("Album 2"));
        assert!(seeks(&asked).is_empty() && !test.app.now_open);
    }

    #[test]
    fn a_right_click_on_the_title_still_opens_its_menu() {
        let (mut test, _) = watched_flood();
        let title = only(&test.frame(vec![]), "Song 2").center();
        test.press(title, PointerButton::Secondary);
        assert!(test.frame(vec![]).contains("Add to queue"));

        let (mut test, asked) = watched_flood();
        test.frame(vec![Event::PointerMoved(title)]);
        test.frame(vec![button(title, PointerButton::Secondary, true)]);
        move_to(&mut test, title + vec2(TENTH, 0.0));
        assert!(!test.app.scrubbing);
        test.frame(vec![button(title + vec2(TENTH, 0.0), PointerButton::Secondary, false)]);
        test.frame(vec![]);
        assert_eq!((test.app.position, seeks(&asked)), (100.0, vec![]));
    }

    #[test]
    fn a_drag_that_starts_on_an_artist_seeks() {
        let (mut test, asked) = watched_flood();
        let artist = only(&test.frame(vec![]), "Artist 2").center();
        let before = page(&test);
        after_drag(&mut test, artist, TENTH);
        assert_eq!((seeks(&asked), page(&test)), (vec![120.0], before));
    }

    #[test]
    fn a_drag_that_starts_on_the_jam_note_seeks() {
        let mut test = flood(WINDOW);
        test.app.join_silent_jam();
        let mut room = Room::new();
        room.queue.push(Entry { id: ([1; 8], 1), track: song(2), added_by: [1; 8], duration_ms: None });
        room.play = Play::Paused { entry: ([1; 8], 1), pos: 100.0 };
        test.app.jam.as_mut().unwrap().room = std::sync::Arc::new(room);
        for _ in 0..5 {
            test.frame(vec![]);
        }
        let drawn = test.frame(vec![]);
        let note = drawn.containing("LISTENING")[0].center();
        let from = test.app.position;
        press(&mut test, note);
        move_to(&mut test, note + vec2(TENTH, 0.0));
        assert!(test.app.scrubbing);
        assert_eq!(test.app.scrub.round(), (from + 20.0).round());
        let_go(&mut test, note + vec2(TENTH, 0.0));
        let sought = test.app.sought_place().expect("a seek");
        assert_eq!(sought.round(), (from + 20.0).round());
        assert_eq!((test.app.drawer, test.app.queue_open, test.app.now_open), (None, false, false));
        test.click(note);
        assert_eq!(test.app.drawer, Some(Drawer::Jam), "it is the note that opens the jam");
    }

    #[test]
    fn a_slip_on_a_button_seeks_nothing() {
        let (mut test, asked) = watched_flood();
        // While a song loads, the app itself remembers whether it is to play.
        (test.app.loading, test.app.autoplay) = (Some(2), true);
        let play = only(&test.frame(vec![]), icons::PAUSE).center();
        after_drag(&mut test, play, TENTH);
        assert_eq!((seeks(&asked), test.app.playing, test.app.now_open), (vec![], true, false));
        test.click(play);
        assert!(!test.app.playing, "it is the button that was slipped off");
    }

    #[test]
    fn a_drag_on_the_volume_changes_the_volume_only() {
        let (mut test, asked) = watched_flood();
        test.app.cfg.volume = 0.2;
        let speaker = only(&test.frame(vec![]), icons::SPEAKER_LOW).center();
        after_drag(&mut test, speaker + vec2(40.0, 0.0), 40.0);
        assert!(seeks(&asked).is_empty());
        assert!(test.app.cfg.volume > 0.3, "{}", test.app.cfg.volume);
    }

    #[test]
    fn board_seeks_from_its_title_too() {
        let mut test = TestApp::new(WINDOW);
        test.pick(read(include_str!("../../../examples/themes/board.toml")).unwrap());
        test.wait_for_fonts();
        let title = only(&test.frame(vec![]), "Song 2").center();
        let before = page(&test);
        assert_eq!(after_drag(&mut test, title, TENTH), 120.0);
        assert_eq!(page(&test), before);
    }

    #[test]
    fn glass_takes_no_drag() {
        let mut test = glass();
        let title = only(&test.frame(vec![]), "Song 2").center();
        assert_eq!(after_drag(&mut test, title, TENTH), 100.0);
    }

    #[test]
    fn an_element_can_keep_drags_to_itself() {
        let quiet = "drag = \"seek\"\n[main.time]\ndrag = \"none\"";
        assert_eq!(after_drag(&mut dragged(quiet), EMPTY, TENTH), 100.0);
        let clicked = "drag = \"seek\"\n[main.time]\nclick = \"play\"";
        assert_eq!(after_drag(&mut dragged(clicked), EMPTY, TENTH), 120.0, "a click of its own is no drag of its own");
        assert_eq!(after_drag(&mut dragged("click = \"detail\""), EMPTY, TENTH), 100.0);
    }

    #[test]
    fn a_click_does_what_the_file_says() {
        let clicked = |keys: &str| {
            let mut test = dragged(keys);
            // While a song loads, the app itself remembers whether it is to play.
            test.app.loading = Some(2);
            test.app.autoplay = true;
            test.click(EMPTY);
            (test.app.now_open, !test.app.playing)
        };
        let [nothing, detail, play] = [(false, false), (true, false), (false, true)];
        for (word, does) in [("detail", detail), ("play", play), ("none", nothing)] {
            assert_eq!(clicked(&format!("click = \"{word}\"")), does, "the group: {word}");
            assert_eq!(clicked(&format!("click = \"detail\"\n[main.time]\nclick = \"{word}\"")), does, "the element: {word}");
        }
    }

    #[test]
    fn a_song_that_ends_during_a_drag_takes_the_drag_with_it() {
        let ends: [State; 4] = [
            ("the next song", |app| app.current = Some(song(3))),
            ("the last song is over", |app| app.finished = true),
            ("no song", |app| app.current = None),
            ("no length", |app| app.duration = 0.0),
        ];
        for (what, end) in ends {
            let mut test = seeking();
            press(&mut test, EMPTY);
            move_to(&mut test, EMPTY + vec2(TENTH, 0.0));
            assert!(test.app.scrubbing);
            end(&mut test.app);
            test.app.position = 1.0;
            test.frame(vec![]);
            assert!(!test.app.scrubbing, "{what}");
            move_to(&mut test, EMPTY + vec2(2.0 * TENTH, 0.0));
            let_go(&mut test, EMPTY + vec2(2.0 * TENTH, 0.0));
            assert_eq!(test.app.position, 1.0, "{what}");
        }
    }

    #[test]
    fn a_drag_on_the_seek_bar_does_not_reach_into_the_next_song() {
        let from = pos2(720.0, 866.0);
        let mut test = glass();
        press(&mut test, from);
        move_to(&mut test, from + vec2(50.0, 0.0));
        assert!(test.app.scrubbing);
        test.app.current = Some(song(3));
        test.app.position = 1.0;
        move_to(&mut test, from + vec2(80.0, 0.0));
        let_go(&mut test, from + vec2(80.0, 0.0));
        assert_eq!(test.app.position, 1.0);
    }

    #[test]
    fn nothing_is_dragged_without_a_place_to_go_to() {
        let states: [State; 4] = [
            ("no song", |app| app.current = None),
            ("no length", |app| app.duration = 0.0),
            ("the song is over", |app| app.finished = true),
            ("a jam in which nothing plays", |app| app.join_silent_jam()),
        ];
        for (what, set) in states {
            let mut test = seeking();
            set(&mut test.app);
            press(&mut test, EMPTY);
            move_to(&mut test, EMPTY + vec2(TENTH, 0.0));
            assert!(!test.app.scrubbing, "{what}");
            let_go(&mut test, EMPTY + vec2(TENTH, 0.0));
            assert_eq!(test.app.position, 100.0, "{what}");
        }
    }

    #[test]
    fn the_time_has_a_length_only_if_it_is_known() {
        let mut test = seeking();
        only(&test.frame(vec![]), "1:40 / 3:20");
        test.app.duration = 0.0;
        only(&test.frame(vec![]), "1:40");
        test.app.current = None;
        let drawn = test.frame(vec![]);
        assert!(!drawn.contains("1:40") && !drawn.contains("0:00"));
    }

    #[test]
    fn the_status_shows_what_the_file_picks_in_its_order() {
        let status = |show: &[Note], set: fn(&mut App)| {
            let mut test = TestApp::new(WINDOW);
            test.app.now_quality = "HI_RES_LOSSLESS".into();
            test.app.cfg.transition = TransitionMode::Crossfade;
            test.app.cfg.crossfade_secs = 6.0;
            set(&mut test.app);
            test.app.status(show)
        };
        let text = |text: &str| Some((false, text.to_string()));
        assert_eq!(status(&[Note::Quality], |_| {}), text("HI-RES LOSSLESS"));
        assert_eq!(status(&[Note::Quality, Note::Crossfade, Note::Jam], |_| {}), text("HI-RES LOSSLESS  ·  CROSSFADE 6.0 s"));
        assert_eq!(status(&[Note::Crossfade, Note::Quality], |_| {}), text("CROSSFADE 6.0 s  ·  HI-RES LOSSLESS"));
        assert_eq!(status(&[Note::Crossfade, Note::Jam], |_| {}), text("CROSSFADE 6.0 s"));
        assert_eq!(status(&[Note::Crossfade, Note::Jam], |app| app.cfg.set_transition(TransitionMode::Mix)), text("MIX"));
        assert_eq!(status(&[Note::Crossfade], |app| app.cfg.set_transition(TransitionMode::Off)), None);
        assert_eq!(status(&[Note::Quality], |app| app.current = None), None);
        assert_eq!(status(&[Note::Quality], |app| app.now_quality.clear()), None);
        let (jam, shown) = status(&[Note::Quality, Note::Crossfade, Note::Jam], App::join_silent_jam).unwrap();
        assert!(jam && shown.starts_with("HI-RES LOSSLESS  ·  ") && shown.contains("LISTENING") && !shown.contains("CROSSFADE"), "{shown}");
    }

    #[test]
    fn the_status_shows_the_rate_of_the_song_and_the_one_it_is_converted_to() {
        let status = |rate, decoded_rate, out_rate| {
            let mut test = TestApp::new(WINDOW);
            test.app.now_signal =
                Some(Signal { song: 2, codec: None, rate, channels: 2, bits: None, decoded_rate, loudness: None, out_rate, out_format: "f32".into() });
            test.app.status(&[Note::Rate]).map(|(_, text)| text)
        };
        assert_eq!(status(44_100, 44_100, 44_100).as_deref(), Some("44.1 kHz"));
        assert_eq!(status(192_000, 192_000, 192_000).as_deref(), Some("192 kHz"));
        assert_eq!(status(96_000, 96_000, 48_000).as_deref(), Some("96 kHz → 48 kHz"));
        // HE-AAC, of which only the core is decoded, still leaves at the rate of the song
        assert_eq!(status(44_100, 22_050, 44_100).as_deref(), Some("44.1 kHz"));

        let mut test = TestApp::new(WINDOW);
        assert_eq!(test.app.status(&[Note::Rate]), None);
        test.app.now_signal =
            Some(Signal { song: 2, codec: None, rate: 44_100, channels: 2, bits: None, decoded_rate: 44_100, loudness: None, out_rate: 44_100, out_format: "f32".into() });
        test.app.current = None;
        assert_eq!(test.app.status(&[Note::Rate]), None);
    }

    /// The speaker after the wheel was turned by a notch over the slider beside it.
    fn wheel_beside_the_speaker(test: &mut TestApp) -> [Rect; 2] {
        for _ in 0..5 {
            test.frame(vec![]);
        }
        test.app.cfg.volume = 0.8;
        let before = only(&test.frame(vec![]), icons::SPEAKER_HIGH);
        test.frame(vec![Event::PointerMoved(before.center() + vec2(60.0, 0.0))]);
        test.frame(vec![Event::MouseWheel { unit: MouseWheelUnit::Line, delta: vec2(0.0, -1.0), modifiers: Modifiers::NONE }]);
        for _ in 0..5 {
            test.frame(vec![]);
        }
        [before, only(&test.frame(vec![]), icons::SPEAKER_HIGH)]
    }

    #[test]
    fn the_wheel_changes_the_volume_in_the_bar() {
        let mut test = glass();
        wheel_beside_the_speaker(&mut test);
        assert_eq!(test.app.cfg.volume, 0.8 - 0.03);
    }

    #[test]
    fn scrolling_a_menu_leaves_the_volume_alone() {
        let mut test = TestApp::new(vec2(480.0, 300.0));
        test.pick(read(include_str!("../../../examples/themes/board.toml")).unwrap());
        test.frame(vec![]);
        let more = only(&test.frame(vec![]), icons::DOTS_THREE);
        test.click(more.center());
        let [before, after] = wheel_beside_the_speaker(&mut test);
        assert!(after.top() < before.top(), "the menu did not scroll: {before:?}, {after:?}");
        assert_eq!(test.app.cfg.volume, 0.8);
    }

    fn asks_for(test: &mut TestApp, id: u64, size: u32) -> bool {
        test.frame(vec![]);
        test.frame(vec![]);
        let wanted = song(id).cover_url(size).unwrap();
        std::iter::from_fn(|| test.commands.try_recv().ok()).filter(|cmd| matches!(cmd, Cmd::Image(url) if *url == wanted)).count() == 1
    }

    #[test]
    fn a_large_cover_in_the_main_view_has_the_next_one_fetched_early() {
        for (cover, is_large) in [("size = 300", true), ("size = 300\neffects = true", true), ("size = 100", false)] {
            let mut test = themed(&format!("columns = [\"1fr\", \"300\"]\nrows = [\"300\", \"44\"]\nlayout = \"\"\"\ncontent cover\ncontrols settings\n\"\"\"\n[main.cover]\n{cover}"));
            assert_eq!(asks_for(&mut test, 3, 750), is_large, "{cover}");
        }
    }

    #[test]
    fn glass_fetches_the_next_large_cover_only_in_the_detail_view() {
        for (window, scale) in [(WINDOW, 1.0), (vec2(960.0, 600.0), 1.25)] {
            let mut test = TestApp::new(window / scale);
            assert!(!asks_for(&mut test, 3, 750), "{window:?}");
            test.app.now_open = true;
            assert!(asks_for(&mut test, 3, 750), "{window:?}");
            test.app.now_open = false;
            test.app.queue_index = 2;
            assert!(!asks_for(&mut test, 4, 750), "{window:?}, closed again");
        }
    }

    /// Plain buttons between a title and the time, without a gap and with nothing left for a "…" menu.
    fn without_a_gap(last: &str, align: &str) -> TestApp {
        let others = ["repeat", "previous", "play", "next", "like", "queue", "volume"].into_iter().filter(|button| *button != last);
        let buttons: Vec<String> = ["shuffle"].into_iter().chain(others).chain([last]).map(|button| format!("\"{button}\"")).collect();
        let mut test = themed(&format!(
            "columns = [\"1fr\"]\nrows = [\"1fr\", \"88\", \"44\"]\nlayout = \"\"\"\ncontent\nbar\nsettings\n\"\"\"\n\
             [main.bar]\ncolumns = [\"300\", \"600\", \"1fr\"]\ncolumn_gap = 0\nrows = [\"1fr\"]\nlayout = \"title controls time\"\nclick = \"detail\"\n\
             [main.controls]\nstyle = \"plain\"\nalign = \"{align}\"\nbuttons = [{}]",
            buttons.join(", ")
        ));
        assert!(test.frame(vec![]).texts(icons::DOTS_THREE).is_empty());
        test
    }

    #[test]
    fn plain_buttons_take_no_clicks_from_beside_their_cell() {
        for align in ["start", "end"] {
            let mut test = without_a_gap("queue", align);
            let cell = place(&test, "controls");
            let is_playing = test.app.playing;
            let (shuffle, x) = (test.app.shuffle_on(), if align == "start" { cell.left() - 8.0 } else { cell.right() + 8.0 });
            test.click(pos2(x, cell.center().y));
            assert_eq!((test.app.shuffle_on(), test.app.drawer, test.app.playing), (shuffle, None, is_playing), "{align}");
            test.app.now_open = false;
            test.frame(vec![]);
            let inside = if align == "start" { cell.left() + 5.0 } else { cell.right() - 5.0 };
            test.click(pos2(inside, cell.center().y));
            assert!(test.app.shuffle_on() != shuffle || test.app.drawer.is_some(), "{align}: the button itself works");
        }
    }

    const GROW: &str = icons::ARROWS_OUT_SIMPLE;
    const LEAVE: &str = icons::ARROWS_IN_SIMPLE;

    fn frames(test: &mut TestApp, count: usize) -> Drawn {
        for _ in 1..count {
            test.frame(vec![]);
        }
        test.frame(vec![])
    }

    /// The icon in the `controls`.
    #[track_caller]
    fn in_controls(test: &mut TestApp, icon: &str) -> Rect {
        let drawn = frames(test, 5);
        let row = place(test, "controls");
        let found: Vec<Rect> = drawn.texts(icon).into_iter().filter(|at| row.contains(at.center())).collect();
        assert_eq!(found.len(), 1, "{icon:?} in {row:?}");
        found[0]
    }

    fn hint(test: &mut TestApp, at: Pos2) -> Drawn {
        frames(test, 60);
        test.frame(vec![Event::PointerMoved(at)]);
        frames(test, 60)
    }

    fn line_of_the_volume(drawn: &Drawn, row: Rect) -> f32 {
        let lines = drawn.shapes.iter().filter_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(line) if line.rect.height() == 4.0 && row.contains(line.rect.center()) => Some(line.rect.width()),
            _ => None,
        });
        lines.fold(0.0, f32::max).round()
    }

    #[test]
    fn the_tooltips_name_their_keys() {
        let mut test = flood(WINDOW);
        let buttons = [icons::SHUFFLE, icons::REPEAT, icons::HEART, icons::QUEUE].map(|icon| in_controls(&mut test, icon).center());
        for (is_on, tips) in [(false, ["Shuffle on (S)", "Repeat: off (R)", "Like (L)", "Queue (Q)"]), (true, ["Shuffle off (S)", "Repeat: all (R)", "Remove from liked songs (L)", "Queue (Q)"])] {
            if is_on {
                (test.app.cfg.shuffle, test.app.cfg.repeat) = (true, crate::config::RepeatMode::All);
                test.app.liked_ids.insert(2);
            }
            for (at, tip) in buttons.into_iter().zip(tips) {
                assert!(hint(&mut test, at).contains(tip), "{tip}");
            }
        }
    }

    #[test]
    fn flood_has_a_button_for_the_full_screen_player() {
        let mut test = flood(WINDOW);
        let [queue, detail] = [icons::QUEUE, GROW].map(|icon| in_controls(&mut test, icon));
        assert!((detail.center().x - queue.center().x - 42.0).abs() <= 1.0, "{queue:?}, {detail:?}");
        assert!((detail.center().x + ui::PLAIN_ICON / 2.0 - place(&test, "controls").right()).abs() <= 1.0, "{detail:?} is not the last");
        assert!(hint(&mut test, detail.center()).contains("Full-screen player (F)"));
        test.click(detail.center());
        assert!(test.app.now_open);
    }

    #[test]
    fn the_full_screen_button_needs_a_song() {
        let mut test = flood(WINDOW);
        test.app.current = None;
        let detail = in_controls(&mut test, GROW).center();
        test.click(detail);
        assert!(!test.app.now_open);

        let mut test = flood(vec2(700.0, 600.0));
        test.app.current = None;
        let more = in_controls(&mut test, icons::DOTS_THREE).center();
        test.click(more);
        let entry = frames(&mut test, 5).containing("Full-screen player")[0].center();
        test.click(entry);
        assert!(!test.app.now_open, "from the menu");
    }

    #[test]
    fn the_volume_slider_is_as_long_as_before() {
        for width in [900.0, 1440.0, 2560.0] {
            let mut test = flood(vec2(width, 900.0));
            let drawn = frames(&mut test, 5);
            assert_eq!(line_of_the_volume(&drawn, place(&test, "controls")), 86.0, "{width}");
        }
    }

    #[test]
    fn all_nine_fit_at_1440() {
        let mut test = flood(WINDOW);
        for icon in [icons::SHUFFLE, icons::SKIP_BACK, icons::PAUSE, icons::SKIP_FORWARD, icons::REPEAT, icons::HEART, icons::SPEAKER_HIGH, icons::QUEUE, GROW] {
            in_controls(&mut test, icon);
        }
        assert!(!frames(&mut test, 1).contains(icons::DOTS_THREE));
    }

    /// Where the icons of the `controls` are.
    fn icons_in_controls(test: &mut TestApp) -> Vec<(&'static str, Option<Rect>)> {
        let drawn = frames(test, 5);
        let row = place(test, "controls");
        let all = [
            icons::SHUFFLE, icons::SKIP_BACK, icons::PAUSE, icons::SKIP_FORWARD, icons::REPEAT, icons::HEART, icons::SPEAKER_HIGH, icons::QUEUE, icons::DOTS_THREE, GROW,
        ];
        all.map(|icon| (icon, drawn.texts(icon).into_iter().find(|at| row.contains(at.center())))).to_vec()
    }

    #[test]
    fn the_button_costs_no_other_button_its_place() {
        let text = include_str!("../../theme/flood.toml");
        let without = text.replace(", \"detail\"]", "]");
        assert_ne!(text, without);
        for width in (640..=900).step_by(20).chain([700, 701, 781, 782]) {
            let [with, without] = [text, &without].map(|text| {
                let mut test = TestApp::new(vec2(width as f32, 900.0));
                test.pick(read(text).unwrap());
                test.wait_for_fonts();
                icons_in_controls(&mut test)
            });
            let [names, others] = [&with, &without].map(|all| all[..9].iter().map(|(icon, at)| (*icon, at.is_some())).collect::<Vec<_>>());
            assert_eq!(names, others, "{width}");
            assert_eq!(with[9].1.is_some(), width >= 782, "{width}");
            if width < 782 {
                assert_eq!(with, without, "{width}");
            }
        }
    }

    #[test]
    fn the_button_is_in_a_menu_that_is_there_anyway() {
        let mut test = flood(vec2(700.0, 900.0));
        let more = in_controls(&mut test, icons::DOTS_THREE).center();
        test.click(more);
        let menu = frames(&mut test, 5);
        let entry = menu.containing("Full-screen player");
        assert_eq!(entry.len(), 1);
        test.click(entry[0].center());
        assert!(test.app.now_open);
    }

    #[test]
    fn beside_a_menu_for_something_else_the_button_is_in_it() {
        for buttons in ["\"play\", \"next\", \"detail\"", "\"play\", \"detail\", \"next\""] {
            // All three would fit, but not with the "…" for the buttons that the theme lacks.
            let mut test = themed(&format!(
                "columns = [\"1fr\"]\nrows = [\"1fr\", \"60\", \"44\"]\nlayout = \"\"\"\ncontent\nbar\nsettings\n\"\"\"\n\
                 [main.bar]\nclick = \"detail\"\ncolumns = [\"1fr\", \"126\"]\nrows = [\"1fr\"]\nlayout = \"title controls\"\n\
                 [main.controls]\nstyle = \"plain\"\nbuttons = [{buttons}]"
            ));
            let there = icons_in_controls(&mut test);
            let is_there = |icon: &str| there.iter().any(|(own, at)| *own == icon && at.is_some());
            assert_eq!([icons::SKIP_FORWARD, GROW, icons::DOTS_THREE].map(is_there), [true, false, true], "{buttons}");
            let more = in_controls(&mut test, icons::DOTS_THREE).center();
            test.click(more);
            assert_eq!(frames(&mut test, 5).containing("Full-screen player").len(), 1, "{buttons}");
        }
    }

    #[test]
    fn a_row_without_the_button_is_as_wide_as_if_it_had_none() {
        let [with, without] = [", \"detail\"", ""].map(|detail| {
            let mut test = themed(&format!(
                "columns = [\"1fr\"]\nrows = [\"1fr\", \"60\", \"60\", \"44\"]\nlayout = \"\"\"\ncontent\ncontrols-rest\nbar\nsettings\n\"\"\"\n\
                 [main.bar]\nclick = \"detail\"\ncolumns = [\"1fr\", \"110\"]\nrows = [\"1fr\"]\nlayout = \"title side\"\n\
                 [main.side]\ncolumns = [\"auto\", \"1fr\"]\nrows = [\"1fr\"]\nlayout = \"controls .\"\n\
                 [main.controls]\nbuttons = [\"play\", \"like\"{detail}]\n\
                 [main.controls-rest]\nclick = \"none\"\nbuttons = [\"shuffle\", \"previous\", \"play\", \"next\", \"repeat\", \"like\", \"volume\", \"queue\"]"
            ));
            (icons_in_controls(&mut test), place(&test, "controls"))
        });
        assert_eq!(with, without);
        assert!(with.0.iter().any(|(icon, at)| *icon == icons::HEART && at.is_some()));
    }

    #[test]
    fn only_a_click_on_an_area_makes_the_button_unnecessary() {
        for (click, is_left_out) in [("detail", true), ("none", false), ("play", false)] {
            for buttons in ["\"play\", \"next\", \"detail\"", "\"play\", \"detail\", \"next\""] {
                // The other row has what this one lacks, so that nothing else needs the menu.
                let mut test = themed(&format!(
                    "columns = [\"1fr\"]\nrows = [\"1fr\", \"60\", \"60\", \"44\"]\nlayout = \"\"\"\ncontent\ncontrols-rest\nbar\nsettings\n\"\"\"\n\
                     [main.bar]\nclick = \"{click}\"\ncolumns = [\"1fr\", \"84\"]\nrows = [\"1fr\"]\nlayout = \"title controls\"\n\
                     [main.controls]\nstyle = \"plain\"\nbuttons = [{buttons}]\n\
                     [main.controls-rest]\nclick = \"none\"\nbuttons = [\"shuffle\", \"previous\", \"play\", \"next\", \"repeat\", \"like\", \"volume\", \"queue\"]"
                ));
                let there = icons_in_controls(&mut test);
                let is_there = |icon: &str| there.iter().any(|(own, at)| *own == icon && at.is_some());
                let expected = [true, is_left_out, false, !is_left_out];
                assert_eq!([icons::PAUSE, icons::SKIP_FORWARD, GROW, icons::DOTS_THREE].map(is_there), expected, "{click}, {buttons}");
                if !is_left_out {
                    let more = in_controls(&mut test, icons::DOTS_THREE).center();
                    test.click(more);
                    assert_eq!(frames(&mut test, 5).containing("Full-screen player").len(), 1, "{click}, {buttons}");
                }
            }
        }
    }

    #[test]
    fn a_view_never_offers_the_full_screen_player_twice() {
        // Nothing but the button opens the detail view, and the row has a menu for what is left out.
        for (column, is_shown) in [("\"1fr\"", true), ("\"110\"", false)] {
            for style in ["round", "plain"] {
                let mut test = themed(&format!(
                    "columns = [\"1fr\"]\nrows = [\"1fr\", \"60\", \"44\"]\nlayout = \"\"\"\ncontent\nbar\nsettings\n\"\"\"\n\
                     [main.bar]\nclick = \"none\"\ncolumns = [{column}]\nrows = [\"1fr\"]\nlayout = \"controls\"\n[main.controls]\nclick = \"none\"\nstyle = \"{style}\"\nbuttons = [\"play\", \"next\", \"repeat\", \"detail\"]"
                ));
                let drawn = frames(&mut test, 5);
                let row = place(&test, "controls");
                assert_eq!(drawn.texts(GROW).iter().filter(|at| row.contains(at.center())).count(), usize::from(is_shown), "{style}");
                let more = in_controls(&mut test, icons::DOTS_THREE).center();
                test.click(more);
                let menu = frames(&mut test, 5);
                assert_eq!(menu.containing("Full-screen player").len(), usize::from(!is_shown), "{style}, shown: {is_shown}");
            }
        }
    }

    #[test]
    fn a_theme_without_the_button_gets_no_entry() {
        let mut test = themed("columns = [\"1fr\"]\nrows = [\"1fr\", \"60\", \"44\"]\nlayout = \"\"\"\ncontent\nbar\nsettings\n\"\"\"\n[main.bar]\nclick = \"detail\"\ncolumns = [\"1fr\", \"300\"]\nrows = [\"1fr\"]\nlayout = \"title controls\"\n[main.controls]\nbuttons = [\"play\"]");
        let more = in_controls(&mut test, icons::DOTS_THREE).center();
        test.click(more);
        let menu = frames(&mut test, 5);
        assert!(menu.contains(&format!("{}  Next", icons::SKIP_FORWARD)) && menu.containing("Full-screen player").is_empty());
    }

    #[test]
    fn a_detail_view_with_the_button_closes_itself() {
        let design = |column: &str| {
            format!(
                "{}[detail]\ncolumns = [{column}]\nrows = [\"44\", \"1fr\", \"60\"]\nlayout = \"\"\"\nclose\nlyrics\ncontrols\n\"\"\"\n\
                 [detail.controls]\nbuttons = [\"play\", \"next\", \"repeat\", \"detail\"]\n",
                include_str!("../../theme/testdata/smallest.toml").split("[detail]").next().unwrap()
            )
        };
        for (column, is_shown) in [("\"1fr\"", true), ("\"110\"", false)] {
            let mut test = TestApp::new(WINDOW);
            test.pick(read(&design(column)).unwrap_or_else(|problem| panic!("{problem}")));
            test.app.now_open = true;
            if is_shown {
                let leave = in_controls(&mut test, LEAVE).center();
                assert!(hint(&mut test, leave).contains("Minimize (Esc)"));
                test.click(leave);
            } else {
                let more = in_controls(&mut test, icons::DOTS_THREE).center();
                test.click(more);
                let menu = frames(&mut test, 5);
                assert!(menu.containing("Full-screen player").is_empty());
                test.click(menu.containing("Minimize")[0].center());
            }
            assert!(!test.app.now_open, "{column}");
        }
    }

    #[test]
    fn a_slider_at_the_end_of_plain_buttons_ends_with_the_cell() {
        for align in ["start", "end"] {
            let mut test = without_a_gap("volume", align);
            let cell = place(&test, "controls");
            let speaker = only(&test.frame(vec![]), icons::SPEAKER_HIGH);
            test.app.cfg.volume = 0.2;
            let end = if align == "end" { cell.right() } else { speaker.center().x + 21.0 + 100.0 };
            // The line of the slider ends 7 points before it.
            test.click(pos2(end - 7.0, cell.center().y));
            assert!(test.app.cfg.volume > 0.97, "{align}: {}", test.app.cfg.volume);
        }
    }

    #[test]
    fn all_eight_buttons_fit_into_one_row() {
        let all = "[\"previous\", \"play\", \"next\", \"shuffle\", \"repeat\", \"like\", \"queue\", \"volume\"]";
        for width in [480.0, 860.0, 1440.0] {
            let mut test = themed(&format!("columns = [\"1fr\"]\nrows = [\"1fr\", \"60\", \"44\"]\nlayout = \"\"\"\ncontent\ncontrols\nsettings\n\"\"\"\n[main.controls]\nbuttons = {all}"));
            test.window = vec2(width, 900.0);
            test.frame(vec![]);
            test.app.wants.clear();
            let drawn = test.frame(vec![]);
            // The card of the liked songs has one too.
            let heart = *drawn.texts(icons::HEART).last().unwrap();
            let speaker = only(&drawn, icons::SPEAKER_HIGH);
            let play = only(&drawn, icons::PAUSE);
            assert!(play.right() < heart.left() && heart.right() < speaker.left(), "{width}");
            assert!(speaker.right() + 50.0 < width, "{width}: no room for the slider beside {speaker:?}");
            test.app.cfg.volume = 0.2;
            test.click(speaker.center() + vec2(60.0, 0.0));
            assert!(test.app.cfg.volume > 0.3, "{width}: {}", test.app.cfg.volume);
            test.click(heart.center());
            assert!(test.app.liked_ids.contains(&2), "{width}");
        }
    }
}
