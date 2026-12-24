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

use color::Duo;
use parts::{ColorName, ColorRef, Role, Roles, Shade, Shape};
use read::Background;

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
    /// Only with the recipe "duo".
    pub duo: Option<Duo>,
}

/// How far controls go towards the glare under the pointer, at most.
const RAISED: f32 = 0.22;
/// The opacity of the reflection below the large cover where it is strongest, as in `cover3d`'s shaders.
const REFLECTED: f32 = 0.62;
/// The alpha of the light around that reflection, of 255.
pub const GLOWING: f32 = 78.0;

/// What something is drawn on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Ground {
    pub color: Color32,
    /// The darkest and the lightest it can get where the wallpaper shines through.
    range: [Color32; 2],
}

impl Ground {
    pub fn flat(color: Color32) -> Self {
        Self { color, range: [color; 2] }
    }

    pub fn under(self, fill: Color32) -> Self {
        Self { color: self.color.blend(fill), range: self.range.map(|color| color.blend(fill)) }
    }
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
            duo: None,
        }
    }

    /// The colours as the file has them. [`Look::on`] makes them readable.
    pub fn duo(duo: Duo, roles: &Roles, shape: &Shape) -> Self {
        let light = |opacity| duo.light.gamma_multiply(opacity);
        let mut look = Self {
            background: duo.dark,
            on_accent: duo.dark,
            text: duo.light,
            text_dim: light(0.8),
            text_weak: light(0.6),
            card: light(0.06),
            card_hover: light(0.12),
            line: light(0.14),
            edge: light(0.16),
            glare: duo.light,
            accent: duo.light,
            accent_dim: light(0.27),
            panel: duo.dark,
            panel_clear: duo.dark.gamma_multiply(0.6),
            panel_solid: duo.dark,
            menu_edge: light(0.3),
            code_ground: light(0.08),
            sign_in_text: duo.dark,
            duo: Some(duo),
            ..Self::glass(Song::default())
        };
        for (role, color) in roles {
            *look.role_mut(*role) = look.color(*color);
        }
        look.background = duo.dark.blend(look.background);
        look.panel_solid = look.background.blend(look.panel_solid);
        look.shaped(*shape)
    }

    /// The same look for what is drawn on `ground`. Glass chooses its colours so that they can be
    /// read, and keeps them.
    pub fn on(self, ground: Ground) -> Self {
        if self.duo.is_none() {
            return self;
        }
        let seen = |color| ground.color.blend(color);
        let [darkest, lightest] = ground.range;
        let bare = [ground.color, darkest, lightest];
        let with_cards = [Color32::TRANSPARENT, self.card, self.card_hover].map(|card| bare.map(|ground| ground.blend(card))).concat();
        let legible = |color| {
            let color = seen(color);
            color::readable_on(color, &with_cards)
                .or_else(|| color::readable_on(color, &bare))
                .unwrap_or_else(|| color::readable(color, ground.color))
        };
        let [text, text_dim, text_weak, accent] = [self.text, self.text_dim, self.text_weak, self.accent].map(legible);
        let on_accent = accent.blend(self.on_accent);

        // How much of a fill can lie under these texts.
        let share = |fill: Color32, texts: &[Color32]| {
            let hides = |share: &f32| {
                let fill = fill.gamma_multiply(*share);
                bare.iter().any(|ground| texts.iter().any(|text| color::contrast(*text, ground.blend(fill)) < color::READABLE))
            };
            (0..=20_u8).rev().map(|step| f32::from(step) / 20.0).find(|share| !hides(share)).unwrap_or(0.0)
        };
        let thinned = |fill: Color32, texts: &[Color32]| fill.gamma_multiply(share(fill, texts));
        let all = [text, text_dim, text_weak, accent];
        let main = [text, accent];
        let glare = seen(self.glare);
        Self {
            background: ground.color,
            panel_solid: ground.color,
            text,
            text_dim,
            text_weak,
            accent,
            danger: legible(self.danger),
            warn: legible(self.warn),
            ok: legible(self.ok),
            on_accent: color::readable(on_accent, accent),
            sign_in_text: accent.blend(self.sign_in_text),
            card: thinned(self.card, &all),
            card_hover: thinned(self.card_hover, &all),
            code_ground: thinned(self.code_ground, &all),
            accent_dim: thinned(self.accent_dim, &main),
            glare: color::lerp_color(ground.color, glare, share(glare.gamma_multiply(RAISED), &main)),
            ..self
        }
    }

    /// The look for an element on `ground` that has a `color` of its own.
    pub fn element(self, color: Option<ColorRef>, ground: Ground) -> Self {
        let Some(color) = color else { return self.on(ground) };
        let text = ground.color.blend(self.color(color));
        let [darkest, lightest] = ground.range;
        let is_role_of_glass = self.duo.is_none() && matches!(color.base, ColorName::Role(_)) && color.opacity >= 1.0;
        let text = if is_role_of_glass {
            text
        } else {
            color::readable_on(text, &[ground.color, darkest, lightest]).unwrap_or_else(|| color::readable(text, ground.color))
        };
        Self { text, text_dim: ground.color.blend(text.gamma_multiply(0.7)), ..self }.on(ground)
    }

    /// A strong fill under the pointer: lighter by `share`, or in a duo closer to the ground, because
    /// its fills can be as light as the glare already.
    pub fn lit(&self, fill: Color32, share: f32) -> Color32 {
        color::lerp_color(fill, if self.duo.is_some() { self.background } else { self.glare }, share)
    }

    /// `color` where it can be read on `fill`.
    pub fn ink(&self, color: Color32, fill: Color32) -> Color32 {
        if self.duo.is_some() { color::readable(color, fill) } else { color }
    }

    /// The window behind everything else.
    pub fn ground(&self, background: Background) -> Ground {
        match background {
            Background::Color(color) => Ground::flat(self.background.blend(self.color(color))),
            Background::Cover | Background::Fluid if self.duo.is_some() => {
                let veil = self.veil();
                Ground { color: self.background, range: [Color32::BLACK, Color32::WHITE].map(|wall| wall.blend(veil)) }
            }
            Background::Cover | Background::Fluid => Ground::flat(self.background),
        }
    }

    /// What lies over the wallpaper of a duo: as thin as text on it allows, whatever the wallpaper is.
    pub fn veil(&self) -> Color32 {
        let can_be_read = |veil: &Color32| {
            let grounds = [Color32::BLACK, Color32::WHITE].map(|wall| wall.blend(*veil));
            color::readable_on(self.text, &grounds).is_some()
        };
        let veils = [0.8, 0.85, 0.9, 0.95].map(|opacity| self.background.gamma_multiply(opacity));
        veils.into_iter().find(can_be_read).unwrap_or(self.background)
    }

    /// How strong the large cover is mirrored and glows below itself, where its title is.
    pub fn reflection(&self) -> f32 {
        let Some(duo) = self.duo else { return 1.0 };
        let can_be_read = |strength: &f32| {
            let glowing = self.background.blend(duo.mid.gamma_multiply(GLOWING / 255.0 * strength));
            [Color32::BLACK, Color32::WHITE].into_iter().all(|cover| {
                let seen = glowing.blend(cover.gamma_multiply(REFLECTED * strength));
                color::contrast(self.text_dim, seen) >= color::READABLE
            })
        };
        (1..=20_u8).rev().map(|step| f32::from(step) / 20.0).find(can_be_read).unwrap_or(0.0)
    }

    pub fn shaped(self, shape: Shape) -> Self {
        let Shape { radius, gap, border } = shape;
        Self { radius, gap, border, ..self }
    }

    pub fn color(&self, color: ColorRef) -> Color32 {
        let base = match color.base {
            ColorName::Hex(color) => color,
            ColorName::Role(role) => self.role(role),
            ColorName::Shade(shade) => {
                let duo = self.duo.unwrap_or(Duo { dark: self.background, mid: self.panel_solid, light: self.text });
                match shade {
                    Shade::Dark => duo.dark,
                    Shade::Mid => duo.mid,
                    Shade::Light => duo.light,
                }
            }
        };
        base.gamma_multiply(color.opacity)
    }

    fn role(mut self, role: Role) -> Color32 {
        *self.role_mut(role)
    }

    fn role_mut(&mut self, role: Role) -> &mut Color32 {
        match role {
            Role::Background => &mut self.background,
            Role::OnAccent => &mut self.on_accent,
            Role::Text => &mut self.text,
            Role::TextDim => &mut self.text_dim,
            Role::TextWeak => &mut self.text_weak,
            Role::Card => &mut self.card,
            Role::CardHover => &mut self.card_hover,
            Role::Line => &mut self.line,
            Role::Edge => &mut self.edge,
            Role::Glare => &mut self.glare,
            Role::Accent => &mut self.accent,
            Role::AccentDim => &mut self.accent_dim,
            Role::Panel => &mut self.panel,
            Role::PanelClear => &mut self.panel_clear,
            Role::PanelSolid => &mut self.panel_solid,
            Role::Danger => &mut self.danger,
            Role::Warn => &mut self.warn,
            Role::Ok => &mut self.ok,
            Role::MenuEdge => &mut self.menu_edge,
            Role::CodeGround => &mut self.code_ground,
            Role::SignInText => &mut self.sign_in_text,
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

    /// A neutral step between dark and light: 0 is black, 255 the lightest. In a duo, 0 is the ground.
    pub fn tone(&self, grey: u8) -> Color32 {
        let from = if self.duo.is_some() { self.background } else { Color32::BLACK };
        color::lerp_color(from, self.glare, f32::from(grey) / 255.0)
    }
}

thread_local! {
    static CURRENT: Cell<Look> = Cell::new(Look::glass(Song::default()));
    static FILE: Cell<Look> = Cell::new(Look::glass(Song::default()));
}

/// The look to draw with now. It changes with the song, so it is not kept between frames.
pub fn look() -> Look {
    CURRENT.get()
}

/// The look as the theme has it, whatever is drawn now and on what.
pub fn file_look() -> Look {
    FILE.get()
}

/// The look for menus and dialogs.
pub fn popup_look() -> Look {
    let look = file_look();
    look.on(Ground::flat(look.panel_solid))
}

pub fn set_look(look: Look) {
    FILE.set(look);
    CURRENT.set(popup_look());
}

/// Draws something with a look of its own.
pub fn with_look<R>(look: Look, f: impl FnOnce() -> R) -> R {
    struct Restore(Look);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.set(self.0);
        }
    }
    let _restore = Restore(CURRENT.replace(look));
    f()
}

#[cfg(test)]
mod tests {
    use super::reader::Word;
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

    const SHAPE: Shape = Shape { radius: 4.0, gap: 8.0, border: 2.0 };
    const VIOLET: Duo = Duo {
        dark: Color32::from_rgb(0x1b, 0x10, 0x30),
        mid: Color32::from_rgb(0x5b, 0x3f, 0x9e),
        light: Color32::from_rgb(0xd9, 0xc8, 0xff),
    };
    const PAPER: Duo = Duo {
        dark: Color32::from_rgb(0xf4, 0xef, 0xe6),
        mid: Color32::from_rgb(0x88, 0x85, 0x7f),
        light: Color32::from_rgb(0x1b, 0x1a, 0x18),
    };

    fn hex(color: Color32) -> ColorRef {
        ColorRef { base: ColorName::Hex(color), opacity: 1.0 }
    }

    fn shade(shade: Shade, opacity: f32) -> ColorRef {
        ColorRef { base: ColorName::Shade(shade), opacity }
    }

    fn texts(look: &Look) -> [(&'static str, Color32); 7] {
        [
            ("text", look.text), ("text_dim", look.text_dim), ("text_weak", look.text_weak), ("accent", look.accent),
            ("danger", look.danger), ("warn", look.warn), ("ok", look.ok),
        ]
    }

    #[test]
    fn a_duo_gives_every_role_a_colour() {
        let l = Look::duo(VIOLET, &vec![], &SHAPE);
        let light = |opacity| VIOLET.light.gamma_multiply(opacity);
        let expected = [
            (l.background, VIOLET.dark), (l.text, VIOLET.light), (l.text_dim, light(0.8)), (l.text_weak, light(0.6)),
            (l.accent, VIOLET.light), (l.on_accent, VIOLET.dark), (l.accent_dim, light(0.27)), (l.card, light(0.06)),
            (l.card_hover, light(0.12)), (l.line, light(0.14)), (l.edge, light(0.16)), (l.glare, VIOLET.light),
            (l.panel, VIOLET.dark), (l.panel_clear, VIOLET.dark.gamma_multiply(0.6)), (l.panel_solid, VIOLET.dark),
            (l.menu_edge, light(0.3)), (l.code_ground, light(0.08)), (l.sign_in_text, VIOLET.dark),
        ];
        for (at, (is, should)) in expected.into_iter().enumerate() {
            assert_eq!(is, should, "colour {at}");
        }
        let glass = Look::glass(Song::default());
        assert_eq!([l.danger, l.warn, l.ok], [glass.danger, glass.warn, glass.ok]);
        assert_eq!([l.radius, l.gap, l.border], [4.0, 8.0, 2.0]);
    }

    #[test]
    fn a_file_can_set_every_role() {
        for (at, (name, role)) in Role::WORDS.iter().enumerate() {
            let own = Color32::from_rgb(200, 10, at as u8);
            assert_eq!(Look::duo(VIOLET, &vec![(*role, hex(own))], &SHAPE).role(*role), own, "{name}");
        }
        let half = Look::duo(VIOLET, &vec![(Role::Panel, shade(Shade::Mid, 0.5))], &SHAPE);
        assert_eq!(half.panel, VIOLET.mid.gamma_multiply(0.5));
    }

    #[test]
    fn all_text_can_be_read_on_its_ground() {
        let white = hex(Color32::WHITE);
        let roles = [vec![], vec![(Role::Text, shade(Shade::Mid, 0.5)), (Role::Accent, shade(Shade::Dark, 1.0))], vec![(Role::Panel, white)]];
        let grey = Duo { dark: Color32::from_gray(118), mid: Color32::from_gray(120), light: Color32::from_gray(125) };
        for (duo, roles) in [VIOLET, PAPER, grey].into_iter().flat_map(|duo| roles.iter().map(move |roles| (duo, roles))) {
            let file = Look::duo(duo, roles, &SHAPE);
            let window = file.ground(Background::Cover);
            for ground in [window, Ground::flat(file.background).under(file.panel), window.under(file.panel_clear), Ground::flat(file.panel_solid)] {
                let l = file.on(ground);
                for (name, text) in texts(&l) {
                    for ground in [ground.color, ground.range[0], ground.range[1]] {
                        assert!(color::contrast(text, ground) >= 4.5, "{name} {text:?} on {ground:?}, {roles:?}");
                    }
                }
                assert!(color::contrast(l.on_accent, l.accent) >= 4.5);
                assert_eq!([l.background, l.panel_solid], [ground.color; 2], "controls lie on the same ground");
            }
        }
    }

    #[test]
    fn what_can_be_read_already_stays() {
        let l = Look::duo(VIOLET, &vec![], &SHAPE).on(Ground::flat(VIOLET.dark));
        assert_eq!([l.text, l.accent], [VIOLET.light; 2]);
        assert_eq!(l.text_dim, VIOLET.dark.blend(VIOLET.light.gamma_multiply(0.8)));
        assert_eq!(l.warn, Look::glass(Song::default()).warn);
        let l = Look::duo(PAPER, &vec![], &SHAPE).on(Ground::flat(PAPER.dark));
        assert_ne!(l.warn, Look::glass(Song::default()).warn, "Glass's yellow on paper");
    }

    #[test]
    fn selected_text_can_be_read() {
        for duo in [VIOLET, PAPER] {
            let l = Look::duo(duo, &vec![(Role::AccentDim, shade(Shade::Light, 1.0))], &SHAPE).on(Ground::flat(duo.dark));
            assert!(color::contrast(l.text, duo.dark.blend(l.accent_dim)) >= 4.5, "{:?}", l.accent_dim);
            assert!(l.accent_dim.a() > 20, "still to be seen: {:?}", l.accent_dim);
        }
    }

    #[test]
    fn the_wallpaper_leaves_room_for_text() {
        for grey in 0..=255 {
            let duo = Duo { dark: Color32::from_gray(grey), ..VIOLET };
            let ground = Look::duo(duo, &vec![], &SHAPE).ground(Background::Fluid);
            assert!(color::readable_on(Color32::RED, &ground.range).is_some(), "{grey}: {ground:?}");
        }
        let dark = Look::duo(VIOLET, &vec![], &SHAPE).ground(Background::Cover);
        assert_ne!(dark.range[0], dark.range[1], "the wallpaper can be seen");
    }

    #[test]
    fn the_reflection_of_a_cover_leaves_text_readable() {
        assert_eq!(Look::glass(Song::default()).reflection(), 1.0);
        for grey in 0..=255 {
            let duo = Duo { dark: Color32::from_gray(grey), ..VIOLET };
            let l = Look::duo(duo, &vec![], &SHAPE).on(Ground::flat(duo.dark));
            for cover in [Color32::BLACK, Color32::WHITE] {
                let seen = l.background.blend(cover.gamma_multiply(REFLECTED * l.reflection()));
                assert!(color::contrast(l.text_dim, seen) >= 4.4, "{grey}: {:?} on {seen:?}", l.text_dim);
            }
        }
        assert!(Look::duo(VIOLET, &vec![], &SHAPE).on(Ground::flat(VIOLET.dark)).reflection() > 0.2, "it can still be seen");
    }

    #[test]
    fn glass_moves_no_colour() {
        let glass = Look::glass(Song { light: 1.0, ..Song::default() });
        assert_eq!(glass.on(Ground::flat(Color32::WHITE)), glass);
        assert_eq!(glass.ink(Color32::WHITE, Color32::WHITE), Color32::WHITE);
        let accent = ColorRef { base: ColorName::Role(Role::Accent), opacity: 1.0 };
        assert_eq!(glass.element(Some(accent), Ground::flat(Color32::WHITE)).text, glass.accent);
        assert_eq!(glass.element(None, Ground::flat(Color32::WHITE)), glass);
    }

    #[test]
    fn an_elements_colour_can_be_read_too() {
        for look in [Look::glass(Song::default()), Look::duo(VIOLET, &vec![], &SHAPE)] {
            let ground = Ground::flat(look.background);
            let l = look.element(Some(hex(Color32::from_rgb(40, 0, 0))), ground);
            assert!(color::contrast(l.text, look.background) >= 4.5, "{:?}", l.text);
            let red = Color32::from_rgb(255, 120, 120);
            let l = look.element(Some(hex(red)), ground);
            assert_eq!(l.text, red);
            let dim = look.background.blend(red.gamma_multiply(0.7));
            if look.duo.is_some() {
                assert!(color::contrast(l.text_dim, look.background) >= 4.5 && l.text_dim.r() > l.text_dim.b(), "{:?}", l.text_dim);
            } else {
                assert_eq!(l.text_dim, dim);
            }
        }
    }

    #[test]
    fn an_elements_colour_stays_in_that_element() {
        let before = look();
        let red = Look { text: Color32::RED, ..before };
        assert_eq!(with_look(red, look), red);
        assert_eq!(look(), before);
        let inner = with_look(red, || (with_look(before, look), look()));
        assert_eq!(inner, (before, red));

        let panic = std::panic::catch_unwind(|| with_look(red, || panic!("in an element")));
        assert!(panic.is_err());
        assert_eq!(look(), before);
    }

    #[test]
    fn menus_have_a_ground_of_their_own() {
        let file = Look::duo(VIOLET, &vec![(Role::PanelSolid, shade(Shade::Light, 1.0))], &SHAPE);
        set_look(file);
        let menu = with_look(file.element(Some(hex(Color32::RED)), file.ground(Background::Cover)), popup_look);
        let now = look();
        set_look(Look::glass(Song::default()));
        assert_eq!((menu, now.panel_solid), (now, VIOLET.light));
        assert!(color::contrast(menu.text, menu.panel_solid) >= 4.5);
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
