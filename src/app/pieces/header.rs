//! Home, the search field and the settings button.

use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};

use super::{first, piece_id};
use crate::app::{App, REWIND_CALL_AFTER, REWIND_CALL_FOR, SEARCH_HINTS};
use crate::link;
use crate::theme::parts::Element;
use crate::theme::{color, look, popup_look, with_look};
use crate::ui::{self, icons, pointer_on_hover};

/// Height of the search field and the header buttons.
pub const HEADER_HEIGHT: f32 = 44.0;
pub const SEARCH_ICON: f32 = 17.0;
/// The house and the gear.
pub const TOP_ICON: f32 = 21.0;
const FIELD: &str = "field";

impl App {
    pub(super) fn piece_home(&mut self, ui: &mut egui::Ui) {
        let home_tile = ui.max_rect();
        let home = ui.interact(home_tile, ui.id().with("button"), egui::Sense::click());
        pointer_on_hover(&home);
        top_tile(ui, home_tile, home.hovered(), false, icons::HOUSE, TOP_ICON, look().text, egui::FontFamily::Proportional);
        if home.on_hover_text("Home").clicked() {
            self.go_home();
        }
    }

    /// Puts the cursor into the search field, the first if the view has several.
    pub fn focus_search(&self, ctx: &egui::Context) {
        let drawing = self.shown_view(&self.design).drawing(ctx.screen_rect().width());
        let Some(name) = first(drawing, Element::Search) else { return };
        let id = piece_id(name).with(FIELD);
        if !ctx.memory(|m| m.has_focus(id)) {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    pub(super) fn piece_search(&mut self, ui: &mut egui::Ui) {
        let l = look();
        // One field drawn by hand: egui's own frame is switched off, so the
        // field never shows a second outline when it gets focus.
        let search_id = ui.id().with(FIELD);
        let in_detail = self.shows_detail();
        let field = ui.max_rect();
        let focused = ui.ctx().memory(|m| m.has_focus(search_id));
        let hovered = ui.rect_contains_pointer(field);
        let border = if focused {
            egui::Stroke::new(1.5_f32, l.accent)
        } else if hovered {
            egui::Stroke::new(l.border, color::with_alpha(l.accent, 110))
        } else {
            l.outline()
        };
        let round = l.pill(HEADER_HEIGHT);
        let back = ui.interact(field, search_id.with("capsule"), egui::Sense::click());
        ui.painter().rect_filled(field, round, if hovered || focused { l.card_hover } else { l.card });
        ui.painter().rect_stroke(field, round, border, egui::StrokeKind::Inside);

        ui.painter().text(
            egui::pos2(field.left() + 20.0, field.center().y),
            egui::Align2::LEFT_CENTER,
            icons::MAGNIFYING_GLASS,
            egui::FontId::proportional(SEARCH_ICON),
            if focused { l.accent } else { l.text_dim },
        );

        let inner = field.shrink2(egui::vec2(44.0, 0.0));
        let resp = ui.put(
            inner,
            egui::TextEdit::singleline(&mut self.search_query)
                .id(search_id)
                .frame(false)
                .hint_text(RichText::new(SEARCH_HINTS[self.search_hint]).color(l.text_dim))
                .horizontal_align(egui::Align::Center)
                .vertical_align(egui::Align::Center)
                .margin(egui::vec2(0.0, 0.0))
                .desired_width(inner.width()),
        );
        if back.clicked() {
            resp.request_focus();
        }
        // clear button
        if !self.search_query.is_empty() {
            let x_rect = egui::Rect::from_center_size(
                egui::pos2(field.right() - 22.0, field.center().y),
                egui::vec2(26.0, 26.0),
            );
            let x = ui.interact(x_rect, search_id.with("clear"), egui::Sense::click());
            pointer_on_hover(&x);
            if x.hovered() {
                ui.painter().circle_filled(x_rect.center(), 12.0, l.line);
            }
            ui.painter().text(
                x_rect.center(),
                egui::Align2::CENTER_CENTER,
                icons::X,
                egui::FontId::proportional(15.0),
                if x.hovered() { l.text } else { l.text_dim },
            );
            if x.on_hover_text("Clear search").clicked() {
                self.search_query.clear();
                self.results = None;
                self.last_query.clear();
                self.search_pending = None;
                resp.request_focus();
            }
        }
        with_look(popup_look(), || self.recent_dropdown(ui.ctx(), field, &resp));
        if resp.changed() {
            if link::parse(&self.search_query).is_some() {
                // a pasted link is looked up right away instead of waiting for a pause
                self.search_pending = None;
                self.perform_search(false);
            } else {
                self.go_search();
                self.search_pending = Some(Instant::now());
            }
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.search_pending = None;
            self.perform_search(true);
            resp.request_focus();
        }
        if in_detail && !self.shows_detail() && ui.memory(|m| m.has_focus(search_id)) {
            // The search has closed the detail view, and the main view's field can be another one.
            self.focus_search(ui.ctx());
        }
    }

    pub(super) fn piece_settings(&mut self, ui: &mut egui::Ui) {
        let l = look();
        let settings_tile = ui.max_rect();
        let id = ui.id().with("button");
        let resp = ui.interact(settings_tile, id, egui::Sense::click());
        pointer_on_hover(&resp);
        let open = self.profile_menu_open && self.profile_menu_button.is_none_or(|button| button == id);
        let color = if open { l.accent } else { l.text };
        top_tile(ui, settings_tile, resp.hovered(), open, icons::GEAR, TOP_ICON, color, egui::FontFamily::Proportional);
        if self.update.available.is_some() || self.rewind_waiting() {
            // a new version is waiting, or the year's Rewind
            let dot = settings_tile.right_top() + egui::vec2(-8.0, 8.0);
            ui.painter().circle_filled(dot, 5.5, l.panel_solid);
            ui.painter().circle_filled(dot, 4.0, l.accent);
        }
        if self.rewind_waiting() {
            // the Rewind is there: three rings go out from the button once after the start
            let t = self.window_opened.elapsed().as_secs_f32() - REWIND_CALL_AFTER;
            if (0.0..REWIND_CALL_FOR).contains(&t) {
                let phase = (t / REWIND_CALL_FOR * 3.0).fract();
                let ring = settings_tile.expand(2.0 + phase * 12.0);
                let alpha = ((1.0 - phase) * 200.0) as u8;
                let color = egui::Color32::from_rgba_unmultiplied(l.accent.r(), l.accent.g(), l.accent.b(), alpha);
                ui.painter().rect_stroke(ring, l.round(12.0 + phase * 6.0), egui::Stroke::new(2.0_f32, color), egui::StrokeKind::Outside);
                ui.ctx().request_repaint();
            } else if t < 0.0 {
                ui.ctx().request_repaint_after(Duration::from_secs_f32(-t));
            }
        }
        if resp.on_hover_text("Settings").clicked() {
            self.profile_menu_open = !open;
            self.profile_menu_button = Some(id);
        }
        self.rects.settings.get_or_insert(settings_tile);
        if self.profile_menu_button == Some(id) {
            self.rects.profile_menu_button = Some(settings_tile);
        }
    }
}

/// A rounded-square glass button of the header, in the colours of the theme.
#[allow(clippy::too_many_arguments)]
pub fn top_tile(
    ui: &egui::Ui,
    tile: egui::Rect,
    hovered: bool,
    active: bool,
    icon: &str,
    size: f32,
    color: Color32,
    family: egui::FontFamily,
) {
    let l = look();
    let (fill, edge) = ui::glass_colors(hovered, active);
    let painter = ui.painter();
    let radius = l.round(14.0);
    painter.rect_filled(tile, radius, fill);
    painter.rect_stroke(tile, radius, egui::Stroke::new(l.border, edge), egui::StrokeKind::Inside);
    // the icon takes a little of the accent too
    let ink = if active { color } else { color::lerp_color(color, l.accent, if hovered { 0.5 } else { 0.3 }) };
    ui::paint_icon(painter, tile.center(), icon, size, l.ink(ink, l.background.blend(fill)), family);
}
