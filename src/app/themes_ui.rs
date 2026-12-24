//! The theme files in the interface: which one is in use, and the picker in
//! *Settings → Appearance → Theme*.

use std::sync::Arc;

use eframe::egui::{self, RichText};

use super::settings_kit::{divider, row, row_below};
use super::{App, pill, ui, icons, open_url};
use crate::theme::look;
use crate::theme::old::{self, CustomTheme};
use crate::theme::read::{glass, Colors, Design};

/// The theme files found in the themes folder, and the ones that could not be read.
pub struct Themes {
    pub list: Vec<CustomTheme>,
    pub problems: Vec<(String, String)>,
}

impl Themes {
    pub fn load() -> Self {
        let (list, problems) = old::discover(&old::themes_dir());
        Self { list, problems }
    }
}

impl App {
    /// The theme file in use, if one is chosen and still exists.
    pub(super) fn custom_theme(&self) -> Option<&CustomTheme> {
        if self.cfg.theme.is_empty() {
            return None;
        }
        self.themes.list.iter().find(|t| t.id == self.cfg.theme)
    }

    pub(super) fn follow_chosen_theme(&mut self) {
        let Colors::Glass { fixed, .. } = &self.design.colors;
        let chosen = self.custom_theme();
        if chosen != fixed.as_ref() {
            self.design = Arc::new(chosen.map_or_else(|| glass().clone(), |theme| Design::with_old_colors(theme.clone())));
        }
    }

    /// The rows of *Settings → Appearance → Theme*.
    pub(super) fn theme_settings(&mut self, ui: &mut egui::Ui) {
        let mut choose: Option<String> = None;
        row_below(
            ui,
            "Theme",
            "Colours for the whole app. The built-in look follows the cover; a theme file sets its own colours (see API.md to make one).",
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    if pill(ui, "Built-in", self.cfg.theme.is_empty(), 90.0).clicked() {
                        choose = Some(String::new());
                    }
                    for t in &self.themes.list {
                        let label = &t.name;
                        let width = 28.0 + label.chars().count() as f32 * 8.0;
                        let about = if t.author.is_empty() { t.description.clone() } else { format!("{} (by {})", t.description, t.author) };
                        if pill(ui, label, self.cfg.theme == t.id, width).on_hover_text(about).clicked() {
                            choose = Some(t.id.clone());
                        }
                    }
                });
                for (name, why) in &self.themes.problems {
                    ui.label(RichText::new(format!("{name}.toml: {why}")).size(12.0).color(look().danger));
                }
            },
        );
        if let Some(id) = choose {
            self.cfg.theme = id;
            self.touch();
        }
        divider(ui);
        let found = match self.themes.list.len() {
            0 => "No theme files yet.".to_string(),
            1 => "One theme file found.".to_string(),
            n => format!("{n} theme files found."),
        };
        row(ui, "Theme files", &found, |ui| {
            if ui::glass_button(ui, icons::ARROW_CLOCKWISE, "Reload").clicked() {
                self.themes = Themes::load();
            }
            if ui::glass_button(ui, icons::FOLDER_OPEN, "Open folder").clicked() {
                let dir = old::themes_dir();
                let _ = std::fs::create_dir_all(&dir);
                open_url(&dir.to_string_lossy());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_example_themes_are_valid() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples").join("themes");
        let (themes, problems) = crate::theme::old::discover(&dir);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(themes.len() >= 3);
    }
}
