//! The theme files in the interface: which one is in use, and the picker in
//! *Settings → Appearance → Theme*.

use std::path::PathBuf;

use eframe::egui::{self, RichText};

use super::settings_kit::{divider, row, row_below};
use super::{App, pill, ui, icons, open_url};
use crate::theme::files::{self, discover, themes_dir, Found};
use crate::theme::look;

pub struct Themes {
    /// The themes folder.
    pub dir: PathBuf,
    /// The themes in it, by the ids of their files.
    pub found: Vec<(String, Found)>,
}

impl Themes {
    pub fn load() -> Self {
        let dir = themes_dir();
        Self { found: discover(&dir), dir }
    }
}

impl App {
    pub(super) fn follow_chosen_theme(&mut self) {
        self.design = files::choose(&self.cfg.theme, &self.themes.found);
    }

    /// The rows of *Settings → Appearance → Theme*.
    pub(super) fn theme_settings(&mut self, ui: &mut egui::Ui) {
        let mut choose: Option<String> = None;
        let mut designs = 0;
        row_below(
            ui,
            "Theme",
            "Colours for the whole app. The built-in look follows the cover; a theme file sets its own colours (see API.md to make one).",
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    if pill(ui, "Built-in", matches!(self.cfg.theme.as_str(), "" | files::GLASS), 90.0).clicked() {
                        choose = Some(String::new());
                    }
                    for (id, found) in &self.themes.found {
                        let Found::Design(t) = found else { continue };
                        designs += 1;
                        let label = &t.name;
                        let width = 28.0 + label.chars().count() as f32 * 8.0;
                        let about = if t.author.is_empty() { t.description.clone() } else { format!("{} (by {})", t.description, t.author) };
                        if pill(ui, label, self.cfg.theme == *id, width).on_hover_text(about).clicked() {
                            choose = Some(id.clone());
                        }
                    }
                });
                let files = self.themes.found.iter().filter_map(|(id, found)| match found {
                    Found::Problem(why) => Some(format!("{id}.toml: {why}")),
                    Found::Design(_) => None,
                });
                for problem in files.chain(self.fonts.problems(&self.design)) {
                    ui.label(RichText::new(problem).size(12.0).color(look().danger));
                }
            },
        );
        if let Some(id) = choose {
            self.cfg.theme = id;
            self.touch();
        }
        divider(ui);
        let found = match designs {
            0 => "No theme files yet.".to_string(),
            1 => "One theme file found.".to_string(),
            n => format!("{n} theme files found."),
        };
        row(ui, "Theme files", &found, |ui| {
            if ui::glass_button(ui, icons::ARROW_CLOCKWISE, "Reload").clicked() {
                self.themes = Themes::load();
            }
            if ui::glass_button(ui, icons::FOLDER_OPEN, "Open folder").clicked() {
                let dir = themes_dir();
                let _ = std::fs::create_dir_all(&dir);
                open_url(&dir.to_string_lossy());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use eframe::egui::vec2;

    use super::super::test_app::TestApp;
    use super::super::SettingsTab;
    use super::*;
    use crate::theme::read::{glass, read};

    #[test]
    fn a_design_from_the_folder_can_be_picked_and_left_again() {
        let own = "format = 2\nname = \"No library\"\n[main]\nlayout = \"\"\"\ncontent\ncontrols\nsettings\n\"\"\"";
        let own = Arc::new(read(own).unwrap());
        let mut test = TestApp::new(vec2(1440.0, 900.0));
        test.app.themes.found =
            vec![("bad".into(), Found::Problem("line 7: why".into())), ("own".into(), Found::Design(own.clone()))];
        test.app.settings_open = true;
        test.app.settings_tab = SettingsTab::Appearance;
        test.frame(vec![]);
        let settings = test.frame(vec![]);
        assert!(settings.contains("bad.toml: line 7: why") && settings.contains("One theme file found."));

        test.click(settings.texts("No library")[0].center());
        assert_eq!(test.app.cfg.theme, "own");
        assert!(Arc::ptr_eq(&test.app.design, &own));
        test.app.settings_open = false;
        test.frame(vec![]);
        assert!(!test.frame(vec![]).contains("Song 2"), "this theme does not name the song");

        test.app.settings_open = true;
        test.frame(vec![]);
        let settings = test.frame(vec![]);
        test.click(settings.texts("Built-in")[0].center());
        assert!(Arc::ptr_eq(&test.app.design, glass()));
    }
}
