//! Home, the search field and the settings button.

use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};

use super::more::usable_search;
use super::piece_id;
use crate::app::{App, REWIND_CALL_AFTER, REWIND_CALL_FOR, SEARCH_HINTS};
use crate::link;
use crate::theme::layout::Placed;
use crate::theme::{color, look, popup_look, with_look};
use crate::ui::{self, icons, pointer_on_hover};

/// Height of the search field and the header buttons.
pub const HEADER_HEIGHT: f32 = 44.0;
pub const SEARCH_ICON: f32 = 17.0;
/// The house and the gear.
pub const TOP_ICON: f32 = 21.0;
const FIELD: &str = "field";
const PAGE_FIELD: &str = "search_page_field";
/// As wide as it gets in Glass.
const PAGE_FIELD_WIDTH: f32 = 520.0;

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

    /// Puts the cursor into the search field, the first if the view has several. Which one that is, the next
    /// drawing of a view says.
    pub fn focus_search(&mut self, ctx: &egui::Context) {
        self.search_wanted = true;
        ctx.request_repaint();
    }

    /// Goes to the main view for a search, before it is decided which view this frame draws.
    pub(in crate::app) fn search_from_detail(&mut self) {
        if self.search_wanted && self.draws_detail() && self.shows_detail() && !self.rects.has_search {
            // `find_search` has to see that there was a drawer.
            let drawer = self.drawer;
            self.go_search();
            self.drawer = drawer;
        }
    }

    pub(super) fn find_search(&mut self, ctx: &egui::Context, placed: &[Placed]) {
        let field = usable_search(placed, ctx.screen_rect().size());
        self.rects.has_search = field.is_some();
        let of_page = egui::Id::new(PAGE_FIELD);
        if let Some(name) = field.filter(|_| ctx.memory(|m| m.has_focus(of_page))) {
            // The rows have made room for the view's own field, and the page has none from now on.
            let own = piece_id(name).with(FIELD);
            if let Some(cursor) = egui::text_edit::TextEditState::load(ctx, of_page) {
                cursor.store(ctx, own);
            }
            ctx.memory_mut(|m| m.request_focus(own));
        }
        if !std::mem::take(&mut self.search_wanted) {
            return;
        }
        if self.drawer.take().is_some() {
            // In this frame, egui still takes the focus from everything that lies under it.
            return self.focus_search(ctx);
        }
        self.close_wall();
        let id = if let Some(name) = field {
            piece_id(name).with(FIELD)
        } else if self.draws_detail() {
            // The field is in the main view, which comes with the next frame.
            return self.focus_search(ctx);
        } else {
            self.go_search();
            of_page
        };
        if !ctx.memory(|m| m.has_focus(id)) {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }

    pub(super) fn piece_search(&mut self, ui: &mut egui::Ui) {
        self.search_field(ui, ui.max_rect(), ui.id().with(FIELD));
    }

    /// For the top of the search page, if the view has no field.
    pub fn page_search(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width().min(PAGE_FIELD_WIDTH);
        let (field, _) = ui.allocate_exact_size(egui::vec2(width, HEADER_HEIGHT), egui::Sense::hover());
        self.search_field(ui, field, egui::Id::new(PAGE_FIELD));
    }

    fn search_field(&mut self, ui: &mut egui::Ui, field: egui::Rect, search_id: egui::Id) {
        let l = look();
        // One field drawn by hand: egui's own frame is switched off, so the
        // field never shows a second outline when it gets focus.
        let in_detail = self.draws_detail();
        let focused = ui.ctx().memory(|m| m.has_focus(search_id));
        let hovered = ui::is_pointed_at(ui, field);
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
                ui::disc(ui.painter(), x_rect.center(), 12.0, l.line);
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
        let open = self.settings_menu_button(&resp);
        let color = if open { l.accent } else { l.text };
        top_tile(ui, settings_tile, resp.hovered(), open, icons::GEAR, TOP_ICON, color, egui::FontFamily::Proportional);
        self.news_dot(ui, settings_tile);
        if self.rewind_waiting() {
            // the Rewind is there: three rings go out from the button once after the start
            let t = self.window_opened.elapsed().as_secs_f32() - REWIND_CALL_AFTER;
            if (0.0..REWIND_CALL_FOR).contains(&t) {
                let phase = (t / REWIND_CALL_FOR * 3.0).fract();
                let ring = settings_tile.expand(2.0 + phase * 12.0);
                let alpha = ((1.0 - phase) * 200.0) as u8;
                let color = color::with_alpha(l.accent, alpha);
                ui.painter().rect_stroke(ring, l.round(12.0 + phase * 6.0), egui::Stroke::new(2.0_f32, color), egui::StrokeKind::Outside);
                ui::repaint_in(ui.ctx(), Duration::ZERO);
            } else if t < 0.0 {
                ui::repaint_in(ui.ctx(), Duration::from_secs_f32(-t));
            }
        }
        resp.on_hover_text("Settings");
    }

    /// A new version is waiting, or the year's Rewind.
    pub(super) fn has_news(&self) -> bool {
        self.update.available.is_some() || self.rewind_waiting()
    }

    pub(super) fn news_dot(&self, ui: &egui::Ui, button: egui::Rect) {
        if self.has_news() {
            let dot = button.right_top() + egui::vec2(-8.0, 8.0);
            ui.painter().circle_filled(dot, 5.5, look().panel_solid);
            ui.painter().circle_filled(dot, 4.0, look().accent);
        }
    }

    /// Whether the menu of this button was open before the click that it may have got.
    pub(super) fn settings_menu_button(&mut self, button: &egui::Response) -> bool {
        let open = self.profile_menu_open && self.profile_menu_button.is_none_or(|id| id == button.id);
        if button.clicked() {
            self.profile_menu_open = !open;
            self.profile_menu_button = Some(button.id);
        }
        let visible = button.interact_rect;
        if visible.is_positive() {
            self.rects.settings.get_or_insert(visible);
        }
        if self.profile_menu_button == Some(button.id) {
            self.rects.profile_menu_button = Some(button.rect);
        }
        open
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
