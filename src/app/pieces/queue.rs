//! The queue, or the jam in its place.

use eframe::egui::{self, RichText, TextStyle, TextWrapMode, WidgetText};

use crate::app::{paint_cover, want_cover_ahead, App, Textures, COVER_ROW};
use crate::model::Track;
use crate::theme::look;
use crate::ui::{self, icons, pointer_on_hover};

pub const CLOSE: f32 = 28.0;

impl App {
    pub(super) fn piece_queue(&mut self, ui: &mut egui::Ui) {
        if self.queue_panel(ui) {
            self.queue_open = false;
        }
    }

    /// The answer is whether the button to close it was clicked.
    pub(super) fn queue_panel(&mut self, ui: &mut egui::Ui) -> bool {
        enum Act {
            Jump(usize),
            Remove(usize),
            Clear,
        }
        let mut act: Option<Act> = None;
        let mut close = false;

        let in_jam = self.in_jam();
        let mut tab = None;
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            if in_jam {
                // the jam has a tab of its own next to the queue
                if ui::pill(ui, "Queue", !self.jam_tab, 64.0).clicked() {
                    tab = Some(false);
                }
                if ui::pill(ui, &format!("{}  Jam", icons::USERS_THREE), self.jam_tab, 64.0).clicked() {
                    tab = Some(true);
                }
            } else {
                title_before(ui, ui::display(RichText::new("Queue").size(18.0)), CLOSE);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = close_button(ui);
            });
        });
        ui.add_space(8.0);
        if let Some(t) = tab {
            self.jam_tab = t;
        }
        if in_jam && self.jam_tab {
            self.jam_panel(ui);
            return close;
        }

        let upcoming = self.upcoming();
        let mut want = Vec::new();
        egui::ScrollArea::vertical()
            .id_salt("queue_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if let Some(track) = &self.current {
                    queue_heading(ui, "Now playing", None);
                    queue_row(ui, &self.textures, track, true, self.jam_added_now().as_deref(), &mut want);
                }
                if upcoming.is_empty() {
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.label(RichText::new("No more tracks in the queue.").color(look().text_dim));
                    });
                    return;
                }
                if queue_heading(ui, "Next up", Some("Clear")) {
                    act = Some(Act::Clear);
                }
                for &idx in upcoming.iter().take(150) {
                    let Some(track) = self.queue.get(idx) else { continue };
                    match queue_row(ui, &self.textures, track, false, self.jam_added_by(idx).as_deref(), &mut want) {
                        QueueClick::Play => act = Some(Act::Jump(idx)),
                        QueueClick::Remove => act = Some(Act::Remove(idx)),
                        QueueClick::None => {}
                    }
                }
            });
        self.request_all(want);

        match act {
            Some(Act::Jump(idx)) => self.queue_jump(idx),
            Some(Act::Remove(idx)) => self.queue_remove(idx),
            Some(Act::Clear) => {
                let mut idxs = self.upcoming();
                idxs.sort_unstable_by(|a, b| b.cmp(a));
                for idx in idxs {
                    self.queue_remove(idx);
                }
            }
            None => {}
        }
        close
    }
}

/// At the start of a row whose end belongs to a button this wide. The fonts of a theme can have letters several
/// times as wide as today's.
pub fn title_before(ui: &mut egui::Ui, title: RichText, button: f32) {
    let room = (ui.available_width() - ui.spacing().item_spacing.x - button).max(0.0);
    let title = WidgetText::from(title).into_galley(ui, Some(TextWrapMode::Truncate), room, TextStyle::Body);
    ui.label(title);
}

pub fn close_button(ui: &mut egui::Ui) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(CLOSE), egui::Sense::click());
    pointer_on_hover(&resp);
    let color = if resp.hovered() { look().text } else { look().text_dim };
    ui::paint_icon(ui.painter(), rect.center(), icons::X, 17.0, color, egui::FontFamily::Proportional);
    resp.clicked()
}

enum QueueClick {
    None,
    Play,
    Remove,
}

/// Small heading in the queue; returns true if its action link was clicked.
fn queue_heading(ui: &mut egui::Ui, title: &str, action: Option<&str>) -> bool {
    let mut clicked = false;
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        title_before(ui, ui::strong(RichText::new(title).size(13.5).color(look().text_dim)), if action.is_some() { 60.0 } else { 0.0 });
        if let Some(label) = action {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                let resp = ui.add(
                    egui::Label::new(RichText::new(label).size(12.5).color(look().text_dim)).sense(egui::Sense::click()),
                );
                pointer_on_hover(&resp);
                clicked = resp.clicked();
            });
        }
    });
    ui.add_space(2.0);
    clicked
}

/// One compact queue entry; the current track is not clickable.
fn queue_row(
    ui: &mut egui::Ui,
    textures: &Textures,
    track: &Track,
    current: bool,
    added_by: Option<&str>,
    want: &mut Vec<String>,
) -> QueueClick {
    let l = look();
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), if added_by.is_some() { 62.0 } else { 50.0 }),
        if current { egui::Sense::hover() } else { egui::Sense::click() },
    );
    if !ui.is_rect_visible(rect) {
        want_cover_ahead(ui, rect, track, want);
        return QueueClick::None;
    }
    let hovered = ui.rect_contains_pointer(rect);
    if current {
        ui::paint_current_row(ui.painter(), rect);
    } else if hovered {
        pointer_on_hover(&resp);
        ui.painter().rect_filled(rect, l.round(10.0), l.card);
    }
    let url = track.cover_url(COVER_ROW);
    let cover_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 30.0, rect.center().y),
        egui::vec2(38.0, 38.0),
    );
    paint_cover(ui, textures, url.as_deref(), cover_rect);
    if let Some(u) = url {
        want.push(u);
    }

    let text_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 58.0, rect.top() + 8.0),
        egui::pos2(rect.right() - 40.0, rect.bottom() - 6.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.spacing_mut().item_spacing.y = 1.0;
    let title = RichText::new(&track.title).size(14.0);
    child.add(egui::Label::new(if current { ui::strong(title.color(l.accent)) } else { title }).truncate());
    child.add(egui::Label::new(RichText::new(track.artist_name()).size(12.0).color(l.text_dim)).truncate());
    if let Some(name) = added_by {
        child.add(egui::Label::new(RichText::new(format!("added by {name}")).size(10.5).color(l.text_dim)).truncate());
    }

    let mut result = QueueClick::None;
    if !current && hovered {
        let x_rect = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 20.0, rect.center().y),
            egui::vec2(28.0, 28.0),
        );
        let x = ui.interact(x_rect, resp.id.with("remove"), egui::Sense::click());
        pointer_on_hover(&x);
        let color = if x.hovered() { l.danger } else { l.text_dim };
        ui::paint_icon(ui.painter(), x_rect.center(), icons::X, 16.0, color, egui::FontFamily::Proportional);
        if x.clicked() {
            result = QueueClick::Remove;
        }
    }
    if matches!(result, QueueClick::None) && resp.clicked() && !current {
        result = QueueClick::Play;
    }
    result
}
