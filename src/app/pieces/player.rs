//! The song that plays, and the buttons for it.

use eframe::egui::{self, Color32, RichText, Vec2};

use super::{corner, styled, text_size, Want};
use crate::app::{artist_links, paint_cover_r, title_link, App, COVER_NOW};
use crate::config::RepeatMode;
use crate::model::format_duration;
use crate::theme::look;
use crate::theme::parts::{Button, Font, Note, Piece};
use crate::transition::TransitionMode;
use crate::ui::{self, icon_button, icons, play_button, pointer_on_hover, thin_slider, Icon};

const SPEAKER_GAP: f32 = 6.0;

impl App {
    /// `opens`: the pointer is where a click opens the detail view.
    pub(super) fn piece_cover(&mut self, ui: &mut egui::Ui, piece: &Piece, opens: bool) {
        // the old cover stays until the new one is loaded: no empty square in between
        let cover_url = self.current.as_ref().and_then(|t| t.cover_url(COVER_NOW));
        if let Some(url) = &cover_url {
            self.request_cover(url);
        }
        match &cover_url {
            Some(u) if self.textures.contains_key(u) => self.bar_cover = Some(u.clone()),
            None => self.bar_cover = None,
            _ => {}
        }
        let cover_rect = ui.max_rect();
        let radius = corner(piece.style.radius);
        paint_cover_r(ui, &self.textures, self.bar_cover.as_deref(), cover_rect, radius);
        if opens {
            ui.painter().rect_filled(cover_rect, radius, Color32::from_black_alpha(130));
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

    pub(super) fn title_text(&self, piece: &Piece) -> RichText {
        let title = self
            .current
            .as_ref().map_or_else(|| "Nothing playing".to_string(), |t| t.title.clone());
        styled(title, &piece.style, Font::Strong, 15.0, None)
    }

    pub(super) fn piece_title(&mut self, ui: &mut egui::Ui, piece: &Piece) {
        self.wants.extend(title_link(ui, self.title_text(piece), self.current.as_ref()).map(Want::Album));
    }

    pub(super) fn artist_size(&self, ui: &egui::Ui, piece: &Piece) -> Vec2 {
        let artists = self.current.as_ref().map(|t| t.artist_list()).unwrap_or_default();
        let names = artists.iter().map(|a| a.name.as_str());
        let commas = artists.iter().skip(1).map(|_| ", ");
        names.chain(commas).map(|text| text_size(ui, artist_text(piece, text), f32::INFINITY)).fold(
            Vec2::ZERO,
            |all, one| egui::vec2(all.x + one.x, all.y.max(one.y).max(30.0)),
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
        Some((note, styled(text, &piece.style, Font::Text, 10.5, Some(look().accent))))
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
        RichText::new(speaker).size(18.0).color(look().text_dim)
    }

    /// All buttons with the room between them, but without the slider of the volume.
    fn buttons_width(&self, ui: &egui::Ui, buttons: &[Button]) -> f32 {
        let own = buttons.iter().map(|button| match button {
            Button::Play => 42.0,
            Button::Like => 26.0,
            Button::Volume => text_size(ui, self.speaker(), f32::INFINITY).x + SPEAKER_GAP,
            Button::Shuffle | Button::Previous | Button::Next | Button::Repeat | Button::Queue => 30.0,
        });
        own.sum::<f32>() + buttons.windows(2).map(|pair| gap(pair[0], pair[1])).sum::<f32>()
    }

    pub(super) fn controls_size(&self, ui: &egui::Ui, buttons: &[Button], room: f32) -> Vec2 {
        let width = self.buttons_width(ui, buttons);
        // 18 points stay free, so that the buttons do not reach the ones beside them.
        let slider = if buttons.contains(&Button::Volume) { (room - width - 18.0).clamp(50.0, 120.0) } else { 0.0 };
        egui::vec2(width + slider, 42.0)
    }

    pub(super) fn piece_controls(&mut self, ui: &mut egui::Ui, buttons: &[Button]) {
        let slider_w = (ui.max_rect().width() - self.buttons_width(ui, buttons)).max(50.0);
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, button) in buttons.iter().enumerate() {
            if i > 0 {
                ui.add_space(gap(buttons[i - 1], *button));
            }
            match button {
                Button::Shuffle => {
                    let shuffle_on = self.shuffle_on();
                    let shuffle_tip = if shuffle_on { "Shuffle off" } else { "Shuffle on" };
                    if icon_button(ui, Icon::Shuffle, 30.0, shuffle_on).on_hover_text(shuffle_tip).clicked() {
                        self.wants.push(Want::Shuffle);
                    }
                }
                Button::Previous => {
                    if icon_button(ui, Icon::Prev, 30.0, false)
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
                    if icon_button(ui, Icon::Next, 30.0, false)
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
                        30.0,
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
                    let liked = cur_id.is_some_and(|id| self.liked_ids.contains(&id));
                    if ui::heart_button(ui, liked, 18.0, cur_id.is_some()).clicked() {
                        self.wants.extend(cur_id.map(|id| Want::Like(id, !liked)));
                    }
                }
                Button::Volume => self.volume(ui, slider_w),
                Button::Queue => {
                    if icon_button(ui, Icon::Queue, 30.0, self.queue_open).on_hover_text("Queue").clicked() {
                        self.wants.push(Want::Queue);
                    }
                }
            }
        }
    }

    fn volume(&mut self, ui: &mut egui::Ui, slider_w: f32) {
        let mute_tip = if self.cfg.volume <= 0.0 { "Unmute (M)" } else { "Mute (M)" };
        let speaker = ui
            .add(egui::Label::new(self.speaker()).sense(egui::Sense::click()))
            .on_hover_text(mute_tip);
        pointer_on_hover(&speaker);
        if speaker.clicked() {
            self.wants.push(Want::Mute);
        }
        ui.add_space(SPEAKER_GAP);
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
                ui.label(RichText::new(format_duration(secs)).size(11.5).color(look().text_dim));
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

fn artist_text(piece: &Piece, text: &str) -> RichText {
    styled(text, &piece.style, Font::Text, 13.0, Some(look().text_dim))
}

/// The room between two neighbours.
fn gap(left: Button, right: Button) -> f32 {
    match (left, right) {
        (Button::Like, _) | (_, Button::Like) => 12.0,
        (Button::Volume, _) | (_, Button::Volume) => 8.0,
        _ => 10.0,
    }
}
