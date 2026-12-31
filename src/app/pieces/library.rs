//! The way around: home, and the playlists of the library.

use std::ops::Range;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText};

use crate::app::{
    allocate_for, overlay_play, paint_cover_r, paint_liked_art, playing_bars, playlist_menu, App, CardState, Dialog, PlAction,
    Textures, View, COVERS_AHEAD, LIKED_UUID,
};
use crate::model::{Playlist, SavedKind};
use crate::theme::{color, look, popup_look, with_look};
use crate::ui::{self, icons, pointer_on_hover};

/// Library width with covers only, and with names, both without its padding.
pub const LIBRARY_COLLAPSED: f32 = 56.0;
pub const LIBRARY_EXPANDED: f32 = 220.0;

impl App {
    /// Liked songs first, then the user's own playlists, then what is saved. Collapsed
    /// it shows only the covers; the button on top slides the names in.
    pub(super) fn piece_nav(&mut self, ui: &mut egui::Ui) {
        let l = look();
        let t = self.sidebar_t;
        let mut want_create = false;
        // home, above the library itself
        let is_open = if self.stage.opening.moves() { self.draws_detail() } else { self.now_open };
        let at_home = self.view == View::Playlists && self.open_playlist.is_none() && !is_open;
        if top_row(ui, icons::HOUSE, "Home", at_home, t).clicked() {
            self.go_home();
        }
        if self.rects.missing.settings_in_nav {
            let settings = top_row(ui, icons::GEAR, "Settings", false, t);
            self.settings_menu_button(&settings);
            self.news_dot(ui, settings.rect);
        }
        ui.add_space(2.0);
        let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter().line_segment([line.left_center() + egui::vec2(6.0, 0.0), line.right_center() - egui::vec2(6.0, 0.0)], egui::Stroke::new(1.0_f32, l.line));
        ui.add_space(8.0);

        // One row of round buttons: the chevron always sits in the middle of the
        // collapsed width (under the home button); "New playlist" and the title
        // appear when the library is open.
        let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), egui::Sense::hover());
        let button = egui::vec2(36.0, 36.0);
        let (icon, tip) = if self.cfg.sidebar_expanded {
            (icons::CARET_DOUBLE_LEFT, "Collapse library")
        } else {
            (icons::CARET_DOUBLE_RIGHT, "Expand library")
        };
        let chevron = egui::Rect::from_center_size(egui::pos2(row.left() + LIBRARY_COLLAPSED / 2.0, row.center().y), button);
        let toggle = ui::round_icon_button(ui, ui.id().with("toggle"), chevron, icon).on_hover_text(tip).clicked();
        if t > 0.3 {
            let fade = |c: Color32| color::with_alpha(c, (((t - 0.3) / 0.7).clamp(0.0, 1.0) * 255.0) as u8);
            ui.painter().text(
                egui::pos2(chevron.right() + 10.0, row.center().y),
                egui::Align2::LEFT_CENTER,
                "Your library",
                egui::FontId::proportional(15.0),
                fade(l.text),
            );
            let plus = egui::Rect::from_center_size(egui::pos2(row.right() - 18.0, row.center().y), button);
            want_create = ui::round_icon_button(ui, ui.id().with("add"), plus, icons::PLUS)
                .on_hover_text("New playlist")
                .clicked();
            if self.downloads.signed_in() {
                let filter = egui::Rect::from_center_size(egui::pos2(row.right() - 58.0, row.center().y), button);
                let (icon, tip) = if self.library_downloads { (icons::X, "Show the whole library") } else { (icons::DOWNLOAD_SIMPLE, "Show only downloads") };
                if ui::round_icon_button(ui, ui.id().with("downloads"), filter, icon).on_hover_text(tip).clicked() {
                    self.library_downloads = !self.library_downloads;
                }
            }
        }
        if toggle {
            self.cfg.sidebar_expanded = !self.cfg.sidebar_expanded;
            self.touch();
        }
        ui.add_space(6.0);

        let all = if self.library_downloads { self.downloaded_playlists(0..usize::MAX) } else { self.known_playlists(0..usize::MAX) };
        // they are not downloads
        let artists: Vec<Playlist> = if self.library_downloads { Vec::new() } else { self.followed().cloned().collect() };
        let open_uuid = self.list_of_page();
        let mut want = Vec::new();
        let mut act: Option<(Playlist, PlAction)> = None;
        egui::ScrollArea::vertical()
            .id_salt("library_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let seen = ui.clip_rect();
                let mut row = |ui: &mut egui::Ui, pl: &Playlist| {
                    let url = pl.cover_url();
                    let selected = open_uuid.as_deref() == Some(pl.uuid.as_str());
                    let sub = what_it_is(pl);
                    let top = ui.cursor().top();
                    // more covers than there is room for would push each other out
                    let is_near = (seen.top() - COVERS_AHEAD..seen.bottom() + COVERS_AHEAD).contains(&top);
                    let st = self.card_state(pl);
                    if let Some(a) = library_row(
                        ui,
                        &self.textures,
                        pl.uuid == LIKED_UUID,
                        url.as_deref(),
                        &pl.title,
                        &sub,
                        selected,
                        &st,
                        t,
                    ) {
                        act = Some((pl.clone(), a));
                    }
                    want.extend(url.filter(|_| is_near));
                };
                all.iter().for_each(|pl| row(ui, pl));
                if self.playlists_loading && self.playlists.is_empty() {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add_space(10.0);
                        ui::spinner(ui);
                        ui.label(RichText::new("Loading playlists…").color(l.text_dim));
                    });
                }
                if !artists.is_empty() {
                    section_word(ui, "Artists", t);
                    artists.iter().for_each(|pl| row(ui, pl));
                }
            });
        self.request_all(want);
        if want_create {
            self.dialog = Some(Dialog::Create { text: String::new() });
        }
        if let Some((pl, mut action)) = act {
            // Collapsed sidebar: a click opens, a second click on the *same*
            // playlist plays. (egui's own double click ignores which widget
            // was hit, so quick clicks on two playlists would count.)
            if matches!(action, PlAction::Open) && t < 0.5 {
                let again = self
                    .lib_click
                    .as_ref()
                    .is_some_and(|(uuid, at)| *uuid == pl.uuid && at.elapsed() < Duration::from_millis(400));
                if again {
                    action = PlAction::Play;
                    self.lib_click = None;
                } else {
                    self.lib_click = Some((pl.uuid.clone(), Instant::now()));
                }
            } else {
                self.lib_click = None;
            }
            self.apply_pl_action(pl, action);
        }
    }

    /// The entry of the library whose page the view shows.
    pub(super) fn list_of_page(&self) -> Option<String> {
        match self.view {
            View::Playlists => self.open_playlist.as_ref().map(|open| open.uuid.clone()),
            View::Artist => self.current_artist.map(|id| format!("artist:{id}")),
            _ => None,
        }
    }

    /// These rows of the library, or without a connection of what is known of it.
    pub(super) fn known_playlists(&self, rows: Range<usize>) -> Vec<Playlist> {
        if self.knows_only_downloads() { self.downloaded_playlists(rows) } else { self.playlists_of_all(rows) }
    }

    pub(super) fn known_playlist_count(&self) -> usize {
        if self.knows_only_downloads() { self.downloaded_lists().count() } else { self.playlists.len() + self.saved_lists().count() + 1 }
    }

    pub(super) fn knows_only_downloads(&self) -> bool {
        self.offline && self.playlists.is_empty() && self.saved_lists().next().is_none()
    }
}

/// The line below the name of an entry.
fn what_it_is(list: &Playlist) -> String {
    let artist = list.creator.as_ref().and_then(|creator| creator.name.as_deref()).filter(|name| !name.is_empty());
    let (what, count) = match (SavedKind::of(&list.uuid), list.known_track_count()) {
        (SavedKind::Mix, _) => return "Mix".into(),
        (SavedKind::Artist, _) => return "Artist".into(),
        (SavedKind::Album, count) => match artist {
            Some(artist) => return format!("Album · {artist}"),
            None => ("Album", count),
        },
        (SavedKind::Playlist, count) => ("Playlist", count),
    };
    count.map_or_else(|| what.into(), |count| format!("{what} · {count} tracks"))
}

/// Before the entries of another kind: a line, and below it the word for them once the names are there.
fn section_word(ui: &mut egui::Ui, word: &str, reveal: f32) {
    let l = look();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), egui::Sense::hover());
    let line = rect.top() + 8.0;
    ui.painter().line_segment([egui::pos2(rect.left() + 6.0, line), egui::pos2(rect.right() - 6.0, line)], egui::Stroke::new(1.0_f32, l.line));
    if reveal > 0.3 {
        let fade = color::with_alpha(l.text_dim, (((reveal - 0.3) / 0.7).clamp(0.0, 1.0) * 255.0) as u8);
        ui.painter().text(egui::pos2(rect.left() + 5.0, rect.bottom() - 4.0), egui::Align2::LEFT_BOTTOM, word, egui::FontId::proportional(13.0), fade);
    }
}

/// The cover in a row, in the middle of the collapsed library.
fn art_rect(row: egui::Rect) -> egui::Rect {
    let side = 46.0;
    egui::Rect::from_min_size(row.min + egui::vec2((LIBRARY_COLLAPSED - side) / 2.0, 6.0), egui::Vec2::splat(side))
}

/// An entry at the top of the library: a tile like the covers below it, with its name when open.
fn top_row(ui: &mut egui::Ui, icon: &str, label: &str, active: bool, reveal: f32) -> egui::Response {
    let l = look();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 58.0), egui::Sense::click());
    pointer_on_hover(&resp);
    let resp = if reveal < 0.5 { resp.on_hover_text(label) } else { resp };
    let hovered = ui::is_pointed_at(ui, rect);
    let row = if active { l.card_hover } else { l.card };
    if active || hovered {
        ui.painter().rect_filled(rect, l.round(10.0), row);
    }
    let art = art_rect(rect);
    let marked = if l.duo.is_some() { l.accent_dim } else { color::with_alpha(l.accent, 46) };
    let fill = if active { marked } else { l.card_hover };
    let under = if active || hovered { l.background.blend(row) } else { l.background }.blend(fill);
    ui.painter().rect_filled(art, l.round(8.0), fill);
    ui.painter().rect_stroke(art, l.round(8.0), egui::Stroke::new(l.border, if active { color::with_alpha(l.accent, 140) } else { l.edge }), egui::StrokeKind::Inside);
    let (color, family) = if active { (l.accent, ui::fill_family()) } else { (l.text, egui::FontFamily::Proportional) };
    ui::paint_icon(ui.painter(), art.center(), icon, 24.0, l.ink(color, under), family);
    if reveal > 0.05 {
        let fade = color::with_alpha(if active { l.accent } else { l.text }, (reveal.clamp(0.0, 1.0) * 255.0) as u8);
        ui.painter().text(
            egui::pos2(art.right() + 10.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(15.0),
            fade,
        );
    }
    resp
}

/// One entry of the library: cover (with play button on hover and the
/// visualizer while playing), title and subtitle.
#[allow(clippy::too_many_arguments)]
fn library_row(
    ui: &mut egui::Ui,
    textures: &Textures,
    liked: bool,
    cover_url: Option<&str>,
    title: &str,
    subtitle: &str,
    selected: bool,
    st: &CardState,
    reveal: f32,
) -> Option<PlAction> {
    let l = look();
    let (rect, resp) = allocate_for(ui, egui::vec2(ui.available_width(), 58.0), st.id);
    if resp.gained_focus() {
        ui.scroll_to_rect(rect, None);
    }
    if !ui.is_rect_visible(rect) && !resp.context_menu_opened() {
        // (the text below takes an id)
        ui.skip_ahead_auto_ids(1);
        // Enter can come before the list has scrolled to the row
        return resp.clicked().then_some(PlAction::Open);
    }
    pointer_on_hover(&resp);
    // collapsed: the name moves into a tooltip
    let resp = if reveal < 0.5 { resp.on_hover_text(title) } else { resp };
    let hovered = ui::is_pointed_at(ui, rect);
    if selected {
        ui.painter().rect_filled(rect, l.round(10.0), l.card_hover);
    } else if hovered {
        ui.painter().rect_filled(rect, l.round(10.0), l.card);
    }
    let art = art_rect(rect);
    // artists are round, also where the theme has square corners
    let corners = if st.uuid.starts_with("artist:") { egui::CornerRadius::from(art.width() / 2.0) } else { l.round(8.0) };
    let collapsed = reveal < 0.5;
    // the dimming and the play button belong to the cover alone
    let over_art = ui::is_pointed_at(ui, art);
    let dim = if over_art {
        120
    } else if st.playing_here {
        150
    } else {
        0
    };
    if liked {
        paint_liked_art(ui, art, l.round(8.0), dim);
    } else {
        paint_cover_r(ui, textures, cover_url, art, corners);
        if dim > 0 {
            ui.painter().rect_filled(art, corners, Color32::from_black_alpha(dim));
        }
    }

    // The bars lie on a cover under a black veil.
    let bars = l.ink_on_cover(l.accent, Color32::from_gray(70));
    let mut action = None;
    if over_art {
        // collapsed: a click opens the playlist (a quick second click plays
        // it, see `piece_nav`); expanded: play button on the cover
        if !collapsed {
            let pause = st.playing_here && st.playing;
            if overlay_play(ui, art.center(), 15.0, pause, resp.id.with("play")).clicked() {
                action = Some(PlAction::Play);
            }
        } else if st.playing_here {
            playing_bars(ui, art.center(), 22.0, bars, &st.bars, st.playing);
        }
    } else if st.playing_here {
        playing_bars(ui, art.center(), 22.0, bars, &st.bars, st.playing);
    }

    let text_rect = egui::Rect::from_min_max(
        egui::pos2(art.right() + 10.0, rect.top() + 10.0),
        egui::pos2(rect.right() - 8.0, rect.bottom() - 8.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.spacing_mut().item_spacing.y = 2.0;
    // names fade in while the sidebar slides open
    let fade = |c: Color32| color::with_alpha(c, (reveal.clamp(0.0, 1.0) * 255.0) as u8);
    let highlight = selected || st.playing_here;
    let t = RichText::new(title).size(14.0).color(fade(if highlight { l.accent } else { l.text }));
    child.add(egui::Label::new(if highlight { ui::strong(t) } else { t }).truncate());
    child.add(egui::Label::new(RichText::new(subtitle).size(12.0).color(fade(l.text_dim))).truncate());

    resp.context_menu(|ui| with_look(popup_look(), || playlist_menu(ui, st, &mut action)));
    if action.is_none()
        && resp.clicked() {
            action = Some(PlAction::Open);
        }
    action
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use eframe::egui::{pos2, PointerButton};

    use super::super::tests::{glass, place};
    use crate::app::PlAction;
    use crate::model::Playlist;
    use crate::net::{Cmd, Ev};

    #[test]
    fn a_collapsed_glass_library_works_as_before() {
        let mut test = glass();
        let nav = place(&test, "nav");
        assert!(nav.width() < 100.0, "collapsed: {nav:?}");
        let evening = pos2(nav.center().x, {
            let row = test.frame(vec![]).texts("Evening")[0];
            row.center().y
        });
        test.click(evening);
        assert_eq!(test.app.open_playlist.as_ref().map(|open| open.uuid.as_str()), Some("Evening"));
        assert!(test.app.pending.is_empty(), "one click only opens it");
        test.click(evening);
        assert!(matches!(&test.app.pending[..], [(playlist, PlAction::Play)] if playlist.uuid == "Evening"), "the second one plays it");

        test.app.pending.clear();
        test.click(evening);
        if let Some((_, at)) = &mut test.app.lib_click {
            *at -= Duration::from_millis(500);
        }
        test.click(evening);
        assert!(test.app.pending.is_empty(), "two slow clicks open it twice");
        assert!(std::iter::from_fn(|| test.commands.try_recv().ok()).any(|cmd| matches!(cmd, Cmd::LoadPlaylist { uuid } if uuid == "Evening")));

        assert!(test.press(evening, PointerButton::Secondary).contains("Edit details"));
        assert!(!test.app.wall.is_open);
    }

    #[test]
    fn a_list_that_fails_ends_the_loading_in_glass_too() {
        let evening = Playlist { uuid: "Evening".into(), title: "Evening".into(), ..Default::default() };
        for waits in [false, true] {
            let mut test = glass();
            test.app.open_playlist_from(&evening);
            assert!(test.app.open_playlist.as_ref().unwrap().loading);
            test.app.playlists_loading = true;
            if waits {
                test.app.with_tracks_of(evening.clone(), PlAction::Queue);
            }
            test.events.send(Ev::TracksFailed { uuid: "Evening".into(), message: "no route".into() }).unwrap();
            test.frame(vec![]);
            assert!(!test.app.open_playlist.as_ref().unwrap().loading && !test.app.playlists_loading);
            assert!(test.app.pending.is_empty());
            let shown = test.app.toast.as_ref().map(|(text, _)| text.as_str());
            assert_eq!(shown, Some(if waits { "Could not load “Evening”: no route" } else { "no route" }));
        }

        let mut test = glass();
        test.app.with_tracks_of(evening, PlAction::Queue);
        test.events.send(Ev::SessionExpired).unwrap();
        test.frame(vec![]);
        assert!(test.app.pending.is_empty() && test.app.user.is_none());
    }
}
