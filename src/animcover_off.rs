//! Takes the place of `animcover` in builds without the `animated-covers` feature: covers stay still.

use eframe::egui;

#[derive(Default)]
pub struct Covers {}

#[allow(clippy::unused_self, reason = "the same calls as in `animcover`")]
impl Covers {
    pub fn update(
        &mut self,
        _ctx: &egui::Context,
        _track: Option<u64>,
        _video: Option<String>,
        _playing: bool,
        _hold_secs: f32,
        _backdrop: bool,
    ) -> Option<egui::ColorImage> {
        None
    }

    pub fn texture(&self, _track: u64) -> Option<egui::TextureId> {
        None
    }
}
