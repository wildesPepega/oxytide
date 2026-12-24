//! The look of the interface: one value with a field per role, so that a theme can change it.

pub mod color;
pub mod files;
pub mod layout;
pub mod old;
pub mod parts;
pub mod read;
pub mod reader;

use std::cell::Cell;

use eframe::egui::{Color32, CornerRadius, Stroke};

use parts::{ColorName, ColorRef, Role, Shape};

/// The colours that follow the song: the accent and a dark tint for the panels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Song {
    pub accent: Color32,
    /// Very dark colour of the glass panels.
    pub tint: Color32,
    /// How light the backdrop is (0 dark … 1 bright): bright ones get more opaque panels.
    pub light: f32,
}

impl Default for Song {
    fn default() -> Self {
        Self { accent: color::DEFAULT_ACCENT, tint: color::DEFAULT_TINT, light: 0.0 }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub background: Color32,
    /// Text and icons on a field of the accent.
    pub on_accent: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub text_weak: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub line: Color32,
    /// The hairline around cards and controls.
    pub edge: Color32,
    /// What a surface mixes towards when it gets lighter.
    pub glare: Color32,
    pub accent: Color32,
    pub accent_dim: Color32,
    pub panel: Color32,
    /// For the full-screen player, where more of the backdrop shows.
    pub panel_clear: Color32,
    /// For menus and dialogs, fully opaque.
    pub panel_solid: Color32,
    pub danger: Color32,
    pub warn: Color32,
    pub ok: Color32,
    pub menu_edge: Color32,
    pub code_ground: Color32,
    /// The label of the sign-in button where its fill is light.
    pub sign_in_text: Color32,
    /// Corner radius of the floating cards.
    pub radius: f32,
    /// Space between the floating cards and to the window's edges.
    pub gap: f32,
    pub border: f32,
}

impl Look {
    /// Dark acrylic glass, tinted by the song and more opaque in front of a bright backdrop.
    pub fn glass(song: Song) -> Self {
        let (accent, tint) = (song.accent, song.tint);
        let background = Color32::from_rgb(11, 12, 18);
        let white = |alpha| color::glass(alpha, 255, 255, 255);
        let tinted = |alpha: f32| color::glass(alpha as u8, tint.r(), tint.g(), tint.b());
        Self {
            background,
            on_accent: background,
            text: Color32::from_rgb(222, 228, 246),
            text_dim: Color32::from_rgb(150, 156, 180),
            text_weak: Color32::from_rgb(118, 121, 130),
            card: white(14),
            card_hover: white(30),
            line: white(34),
            edge: white(40),
            glare: Color32::WHITE,
            accent,
            accent_dim: color::glass(70, accent.r(), accent.g(), accent.b()),
            panel: tinted(178.0 + 48.0 * song.light),
            panel_clear: tinted(118.0 + 70.0 * song.light),
            panel_solid: color::panel_solid_for(tint),
            danger: Color32::from_rgb(243, 139, 168),
            warn: Color32::from_rgb(249, 226, 175),
            ok: Color32::from_rgb(166, 227, 161),
            menu_edge: Color32::from_gray(60),
            code_ground: Color32::from_black_alpha(70),
            sign_in_text: Color32::from_rgb(14, 15, 22),
            radius: 16.0,
            gap: 12.0,
            border: 1.0,
        }
    }

    pub fn shaped(self, shape: Shape) -> Self {
        let Shape { radius, gap, border } = shape;
        Self { radius, gap, border, ..self }
    }

    pub fn color(&self, color: ColorRef) -> Color32 {
        let base = match color.base {
            ColorName::Hex(color) => color,
            ColorName::Role(role) => self.role(role),
        };
        base.gamma_multiply(color.opacity)
    }

    fn role(&self, role: Role) -> Color32 {
        match role {
            Role::Background => self.background,
            Role::OnAccent => self.on_accent,
            Role::Text => self.text,
            Role::TextDim => self.text_dim,
            Role::TextWeak => self.text_weak,
            Role::Card => self.card,
            Role::CardHover => self.card_hover,
            Role::Line => self.line,
            Role::Edge => self.edge,
            Role::Glare => self.glare,
            Role::Accent => self.accent,
            Role::AccentDim => self.accent_dim,
            Role::Panel => self.panel,
            Role::PanelClear => self.panel_clear,
            Role::PanelSolid => self.panel_solid,
            Role::Danger => self.danger,
            Role::Warn => self.warn,
            Role::Ok => self.ok,
            Role::MenuEdge => self.menu_edge,
            Role::CodeGround => self.code_ground,
            Role::SignInText => self.sign_in_text,
        }
    }

    /// A corner that is `points` round where the cards have 16.
    pub fn round(&self, points: f32) -> CornerRadius {
        CornerRadius::same((points * self.radius / 16.0).round() as u8)
    }

    /// The corners of a button, field or chip `height` high: in the proportion of the home
    /// button's (14 on 44), so that they all have the same shape instead of some being capsules.
    pub fn pill(&self, height: f32) -> CornerRadius {
        let radius = height * 14.0 / 44.0 * self.radius / 16.0;
        CornerRadius::same(radius.min(height / 2.0).round() as u8)
    }

    /// The hairline around cards and controls.
    pub fn outline(&self) -> Stroke {
        Stroke::new(self.border, self.edge)
    }

    /// A neutral step between dark and light: 0 is black, 255 the lightest.
    pub fn tone(&self, grey: u8) -> Color32 {
        color::lerp_color(Color32::BLACK, self.glare, f32::from(grey) / 255.0)
    }
}

thread_local! {
    static CURRENT: Cell<Look> = Cell::new(Look::glass(Song::default()));
}

/// The look to draw with now. It changes with the song, so it is not kept between frames.
pub fn look() -> Look {
    CURRENT.get()
}

pub fn set_look(look: Look) {
    CURRENT.set(look);
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui;

    #[test]
    fn glass_is_todays_look() {
        let l = Look::glass(Song::default());
        assert_eq!(l.background, Color32::from_rgb(11, 12, 18));
        assert_eq!(l.on_accent, l.background);
        assert_eq!(l.text, Color32::from_rgb(222, 228, 246));
        assert_eq!(l.text_dim, Color32::from_rgb(150, 156, 180));
        assert_eq!(l.card, color::glass(14, 255, 255, 255));
        assert_eq!(l.card_hover, color::glass(30, 255, 255, 255));
        assert_eq!(l.line, color::glass(34, 255, 255, 255));
        assert_eq!(l.edge, color::glass(40, 255, 255, 255));
        assert_eq!(l.glare, Color32::WHITE);
        assert_eq!(l.danger, Color32::from_rgb(243, 139, 168));
        assert_eq!(l.warn, Color32::from_rgb(249, 226, 175));
        assert_eq!(l.ok, Color32::from_rgb(166, 227, 161));
        assert_eq!(l.panel_solid, Color32::from_rgb(20, 21, 32));
        assert_eq!([l.radius, l.gap, l.border], [16.0, 12.0, 1.0]);
        for grey in [0, 90, 120, 238, 255] {
            assert_eq!(l.tone(grey), Color32::from_gray(grey));
        }
    }

    #[test]
    fn a_full_colour_of_a_file_is_the_looks_own() {
        let l = Look::glass(Song::default());
        for (role, own) in [(Role::Panel, l.panel), (Role::Edge, l.edge), (Role::Accent, l.accent)] {
            assert_eq!(l.color(ColorRef { base: ColorName::Role(role), opacity: 1.0 }), own, "{role:?}");
        }
        let half = l.color(ColorRef { base: ColorName::Hex(Color32::WHITE), opacity: 0.5 });
        assert_eq!(half, Color32::from_rgba_premultiplied(128, 128, 128, 128));
    }

    #[test]
    fn glass_keeps_todays_corners() {
        let l = Look::glass(Song::default());
        for n in [1.0, 3.0, 5.0, 8.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0] {
            assert_eq!(l.round(n), CornerRadius::from(n), "{n}");
        }
        assert_eq!(l.pill(44.0), CornerRadius::same(14));
        assert_eq!(l.pill(24.0), CornerRadius::same(8));
        assert_eq!(l.outline(), Stroke::new(1.0_f32, l.edge));
    }

    #[test]
    fn a_radius_of_zero_makes_everything_square() {
        let l = Look { radius: 0.0, ..Look::glass(Song::default()) };
        assert_eq!(l.round(14.0), CornerRadius::ZERO);
        assert_eq!(l.pill(44.0), CornerRadius::ZERO);
    }

    #[test]
    fn a_large_radius_stays_inside_the_control() {
        let l = Look { radius: 200.0, ..Look::glass(Song::default()) };
        assert_eq!(l.pill(24.0), CornerRadius::same(12));
        assert_eq!(l.round(16.0), CornerRadius::same(200));
        assert_eq!(l.round(30.0), CornerRadius::same(255));
    }

    #[test]
    fn bright_covers_get_more_opaque_panels() {
        let at = |light| Look::glass(Song { light, ..Default::default() });
        assert_eq!((at(0.0).panel.a(), at(1.0).panel.a()), (178, 226));
        assert_eq!((at(0.0).panel_clear.a(), at(1.0).panel_clear.a()), (118, 188));
    }

    #[test]
    fn glass_names_the_last_four_colours() {
        let l = Look::glass(Song::default());
        let mut v = egui::Visuals::dark();
        v.widgets.noninteractive.fg_stroke.color = l.text;
        v.widgets.noninteractive.weak_bg_fill = l.card;
        assert_eq!(l.text_weak, v.weak_text_color());
        assert_eq!(l.menu_edge, egui::Visuals::dark().widgets.open.bg_stroke.color);
        assert_eq!(l.code_ground, Color32::from_black_alpha(70));
        assert_eq!(l.sign_in_text, Color32::from_rgb(14, 15, 22));
    }

    #[test]
    fn glass_keeps_the_colours_of_theme_files() {
        let files = [
            (include_str!("../../examples/themes/cover-with-blue-fallback.toml"), [[138, 180, 248, 255], [37, 49, 68, 70], [10, 18, 30, 178], [6, 12, 20, 118], [18, 29, 48, 255]]),
            (include_str!("../../examples/themes/midnight.toml"), [[138, 180, 248, 255], [37, 49, 68, 70], [10, 12, 22, 178], [6, 8, 14, 118], [18, 21, 36, 255]]),
            (include_str!("../../examples/themes/sunset.toml"), [[255, 184, 108, 255], [70, 50, 29, 70], [19, 12, 16, 178], [12, 8, 11, 118], [31, 21, 28, 255]]),
        ];
        for (text, colours) in files {
            let l = Look::glass(old::parse("t", text).unwrap().theme());
            assert_eq!([l.accent, l.accent_dim, l.panel, l.panel_clear, l.panel_solid].map(|c| c.to_array()), colours);
        }
    }
}
