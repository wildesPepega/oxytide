//! The song that plays, and the buttons for it.

use eframe::egui::{self, Color32, Rect, RichText, Vec2};

use super::{corner, styled, text_size, Want};
use crate::app::{artist_links, paint_cover_r, title_link, App, COVER_NOW};
use crate::config::RepeatMode;
use crate::model::format_duration;
use crate::theme::look;
use crate::theme::parts::{Button, Font, Note, Piece};
use crate::transition::TransitionMode;
use crate::ui::{self, icon_button, icons, play_button, pointer_on_hover, thin_slider, Icon};

pub const TITLE: f32 = 15.0;
pub const ARTIST: f32 = 13.0;
pub const STATUS: f32 = 10.5;
pub const TIME: f32 = 11.5;
pub const SPEAKER: f32 = 18.0;
pub const HEART: f32 = 18.0;
const SPEAKER_GAP: f32 = 6.0;

impl App {
    /// `opens`: the pointer is where a click opens the detail view.
    pub(super) fn piece_cover(&mut self, ui: &mut egui::Ui, piece: &Piece, effects: bool, opens: bool) {
        let cover_rect = ui.max_rect();
        // there is one plate in space: of several covers with effects the first gets it
        match self.current.as_ref().filter(|_| effects && self.rects.effects.is_none()).cloned() {
            Some(track) => {
                self.rects.effects = Some(cover_rect);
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

    fn flat_cover(&mut self, ui: &egui::Ui, piece: &Piece) {
        let cover_rect = ui.max_rect();
        // the old cover stays until the new one is loaded: no empty square in between
        let cover_url = self.current.as_ref().and_then(|t| t.cover_url(picture_size(cover_rect)));
        if let Some(url) = &cover_url {
            self.request_cover(url);
        }
        let small = self.current.as_ref().and_then(|t| t.cover_url(COVER_NOW));
        if cover_url.is_none() {
            self.shown_covers.remove(&ui.id());
        } else if let Some(u) = [cover_url, small].into_iter().flatten().find(|u| self.textures.contains_key(u)) {
            self.shown_covers.insert(ui.id(), u);
        }
        let shown = self.shown_covers.get(&ui.id()).map(String::as_str);
        paint_cover_r(ui, &self.textures, shown, cover_rect, corner(piece.style.radius));
    }

    pub(super) fn title_text(&self, piece: &Piece) -> RichText {
        let title = self
            .current
            .as_ref().map_or_else(|| "Nothing playing".to_string(), |t| t.title.clone());
        styled(title, &piece.style, Font::Strong, TITLE, None)
    }

    pub(super) fn piece_title(&mut self, ui: &mut egui::Ui, piece: &Piece) {
        self.wants.extend(title_link(ui, self.title_text(piece), self.current.as_ref()).map(Want::Album));
    }

    pub(super) fn artist_size(&self, ui: &egui::Ui, piece: &Piece) -> Vec2 {
        let Some(track) = &self.current else { return Vec2::ZERO };
        let artists = track.artist_list();
        let names = artists.iter().map(|a| a.name.as_str());
        let commas = artists.iter().skip(1).map(|_| ", ");
        names.chain(commas).map(|text| text_size(ui, artist_text(piece, text), f32::INFINITY)).fold(
            egui::vec2(0.0, 30.0),
            |all, one| egui::vec2(all.x + one.x, all.y.max(one.y)),
        )
    }

    pub(super) fn piece_artist(&mut self, ui: &mut egui::Ui, piece: &Piece) {
        if let Some(track) = &self.current {
            self.wants.extend(artist_links(ui, &track.artist_list(), |name| artist_text(piece, name)).map(Want::Artist));
        }
    }

    /// The jam takes the place of the crossfade, because it plays without one.
    pub(super) fn status_text(&self, piece: &Piece, show: &[Note]) -> Option<(Note, RichText)> {
        let jam = self.jam_people().filter(|_| show.contains(&Note::Jam));
        let (note, text) = if let Some(n) = jam {
            (Note::Jam, format!("{}  JAM · {n} LISTENING", icons::USERS_THREE))
        } else if show.contains(&Note::Crossfade) && self.cfg.transition == TransitionMode::Crossfade && !self.in_jam() {
            (Note::Crossfade, format!("CROSSFADE {:.1} s", self.cfg.crossfade_secs))
        } else {
            return None;
        };
        Some((note, styled(text, &piece.style, Font::Text, STATUS, Some(look().accent))))
    }

    pub(super) fn piece_status(&mut self, ui: &mut egui::Ui, piece: &Piece, show: &[Note]) {
        match self.status_text(piece, show) {
            Some((Note::Jam, text)) => {
                let jam = ui.add(egui::Label::new(text).sense(egui::Sense::click()).truncate());
                pointer_on_hover(&jam);
                if jam.on_hover_text("Open the jam").clicked() {
                    self.wants.push(Want::Jam);
                }
            }
            Some((Note::Crossfade, text)) => {
                ui.add(egui::Label::new(text).truncate());
            }
            None => {}
        }
    }

    fn speaker(&self) -> RichText {
        let speaker = match self.cfg.volume {
            v if v <= 0.0 => icons::SPEAKER_X,
            v if v < 0.5 => icons::SPEAKER_LOW,
            _ => icons::SPEAKER_HIGH,
        };
        RichText::new(speaker).size(SPEAKER).color(look().text_dim)
    }

    fn speaker_width(&self, ui: &egui::Ui) -> f32 {
        text_size(ui, self.speaker(), f32::INFINITY).x
    }

    pub(super) fn plays_liked(&self) -> bool {
        self.current.as_ref().is_some_and(|track| self.liked_ids.contains(&track.id))
    }

    /// All buttons with the room between them, but without the slider of the volume.
    fn buttons_width(&self, ui: &egui::Ui, buttons: &[Button]) -> f32 {
        let own = buttons.iter().map(|button| match button {
            Button::Play => ui::PLAY_BUTTON,
            Button::Like => 26.0,
            Button::Volume => self.speaker_width(ui) + SPEAKER_GAP,
            Button::Shuffle | Button::Previous | Button::Next | Button::Repeat | Button::Queue => ui::ICON_BUTTON,
        });
        own.sum::<f32>() + buttons.windows(2).map(|pair| gap(pair[0], pair[1])).sum::<f32>()
    }

    pub(super) fn controls_size(&self, ui: &egui::Ui, buttons: &[Button], room: f32) -> Vec2 {
        let width = self.buttons_width(ui, buttons);
        if !buttons.contains(&Button::Volume) {
            return egui::vec2(width, ui::PLAY_BUTTON);
        }
        // How wide the speaker is depends on the interface size, how long the slider is does not.
        let others = width - self.speaker_width(ui) + SPEAKER;
        // 18 points stay free, so that the buttons do not reach the ones beside them.
        let slider = (room - others - 18.0).clamp(50.0, 120.0);
        egui::vec2(width + slider, ui::PLAY_BUTTON)
    }

    pub(super) fn piece_controls(&mut self, ui: &mut egui::Ui, buttons: &[Button]) {
        let slider_w = (ui.max_rect().width() - self.buttons_width(ui, buttons)).max(50.0);
        let from_right = ui.layout().prefer_right_to_left();
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut buttons = buttons.to_vec();
        if from_right {
            buttons.reverse();
        }
        for (i, button) in buttons.iter().enumerate() {
            if i > 0 {
                ui.add_space(gap(buttons[i - 1], *button));
            }
            match button {
                Button::Shuffle => {
                    let shuffle_on = self.shuffle_on();
                    let shuffle_tip = if shuffle_on { "Shuffle off" } else { "Shuffle on" };
                    if icon_button(ui, Icon::Shuffle, shuffle_on).on_hover_text(shuffle_tip).clicked() {
                        self.wants.push(Want::Shuffle);
                    }
                }
                Button::Previous => {
                    if icon_button(ui, Icon::Prev, false)
                        .on_hover_text(format!("Previous (Ctrl + {})", icons::ARROW_LEFT))
                        .clicked()
                    {
                        self.wants.push(Want::Previous);
                    }
                }
                Button::Play => {
                    let play_tip = if self.playing { "Pause (Space)" } else { "Play (Space)" };
                    if play_button(ui, self.playing).on_hover_text(play_tip).clicked() {
                        self.wants.push(Want::Play);
                    }
                }
                Button::Next => {
                    if icon_button(ui, Icon::Next, false)
                        .on_hover_text(format!("Next (Ctrl + {})", icons::ARROW_RIGHT))
                        .clicked()
                    {
                        self.wants.push(Want::Next);
                    }
                }
                Button::Repeat => {
                    let repeat = self.repeat_mode();
                    let repeat_tip = match repeat {
                        RepeatMode::Off => "Repeat: off",
                        RepeatMode::All => "Repeat: all",
                        RepeatMode::One => "Repeat: this track",
                    };
                    if icon_button(
                        ui,
                        Icon::Repeat(repeat == RepeatMode::One),
                        repeat != RepeatMode::Off,
                    )
                    .on_hover_text(repeat_tip)
                    .clicked()
                    {
                        self.wants.push(Want::Repeat);
                    }
                }
                Button::Like => {
                    let cur_id = self.current.as_ref().map(|t| t.id);
                    let liked = self.plays_liked();
                    if ui::heart_button(ui, liked, HEART, cur_id.is_some()).clicked() {
                        self.wants.extend(cur_id.map(|id| Want::Like(id, !liked)));
                    }
                }
                Button::Volume if from_right => {
                    self.volume_slider(ui, slider_w);
                    ui.add_space(SPEAKER_GAP);
                    self.mute_button(ui);
                }
                Button::Volume => {
                    self.mute_button(ui);
                    ui.add_space(SPEAKER_GAP);
                    self.volume_slider(ui, slider_w);
                }
                Button::Queue => {
                    if icon_button(ui, Icon::Queue, self.queue_open).on_hover_text("Queue").clicked() {
                        self.wants.push(Want::Queue);
                    }
                }
            }
        }
    }

    fn mute_button(&mut self, ui: &mut egui::Ui) {
        let mute_tip = if self.cfg.volume <= 0.0 { "Unmute (M)" } else { "Mute (M)" };
        let speaker = ui
            .add(egui::Label::new(self.speaker()).sense(egui::Sense::click()))
            .on_hover_text(mute_tip);
        pointer_on_hover(&speaker);
        if speaker.clicked() {
            self.wants.push(Want::Mute);
        }
    }

    fn volume_slider(&mut self, ui: &mut egui::Ui, slider_w: f32) {
        let mut vol = self.cfg.volume;
        let slider = thin_slider(ui, &mut vol, slider_w)
            .on_hover_text(format!("{} %", (self.cfg.volume * 100.0).round() as i32));
        if slider.changed() {
            self.wants.push(Want::Volume(vol));
        }
        // mouse wheel over the slider changes the volume too
        if slider.hovered() {
            let dy = ui.input(|i| i.raw_scroll_delta.y);
            if dy != 0.0 {
                self.wants.push(Want::Volume((vol + dy.signum() * 0.03).clamp(0.0, 1.0)));
            }
        }
    }

    pub(super) fn piece_seek(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = 8.0;
        let time_w = 40.0;
        let shown = if self.scrubbing { self.scrub } else { self.position };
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
            self.scrubbing = true;
        }
        if resp.changed() {
            self.scrub = f64::from(t) * self.duration;
        }
        if resp.drag_stopped() {
            self.scrubbing = false;
            self.seek(self.scrub.clamp(0.0, self.duration.max(0.0)));
        } else if resp.clicked() {
            self.seek(self.scrub.clamp(0.0, self.duration.max(0.0)));
        }
        time(ui, self.duration, egui::Align::Min);
    }
}

/// Which size of its picture a cover of this size on the screen shows.
pub fn picture_size(cover: Rect) -> u32 {
    if cover.width().round() <= 160.0 { COVER_NOW } else { 750 }
}

fn artist_text(piece: &Piece, text: &str) -> RichText {
    styled(text, &piece.style, Font::Text, ARTIST, Some(look().text_dim))
}

/// The room between two neighbours.
fn gap(left: Button, right: Button) -> f32 {
    match (left, right) {
        (Button::Like, _) | (_, Button::Like) => 12.0,
        (Button::Volume, _) | (_, Button::Volume) => 8.0,
        _ => 10.0,
    }
}
