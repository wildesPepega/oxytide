//! The look of the interface: one value with a field per role, so that a theme can change it.

pub mod color;
pub mod files;
mod font_file;
mod font_steps;
pub mod fonts;
pub mod layout;
pub mod old;
pub mod parts;
pub mod read;
pub mod reader;
pub mod room;
pub mod shipped_fonts;
#[cfg(test)]
pub mod test_fonts;

use std::cell::{Cell, RefCell};

use eframe::egui::{Color32, CornerRadius, Stroke};

use color::{Duo, Ends};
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
    /// The flood can come over what is drawn with it. Red, yellow and green are no colours of their own there.
    pub is_flooded: bool,
}

/// How far controls go towards the glare under the pointer, at most.
const RAISED: f32 = 0.22;
/// The contrast of the lines in Glass, such as the part of a song that is still to come.
const SEEN: f32 = 1.52;
/// The contrast of the reflection of a cover to what is beside it, at most. The blur and the shape of
/// the light leave about 1.6 of it on a dark ground, which is what Glass has.
const MIRRORED: f32 = 2.2;
/// The opacity of the reflection below the large cover where it is strongest.
pub const REFLECTED: f32 = 0.62;
/// How far down the reflection reaches, as a fraction of the cover, and how it fades until there.
pub const MIRROR_DEPTH: f32 = 0.45;
pub const MIRROR_CURVE: f32 = 1.25;
/// The alpha of the light around that reflection, of 255.
pub const GLOWING: f32 = 78.0;

/// What something is drawn on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Ground {
    pub color: Color32,
    /// The darkest and the lightest it can get where the wallpaper shines through.
    range: [Color32; 2],
    /// Whether the file wrote a colour of it although its recipe is "glass".
    pub breaks_glass: bool,
    /// Whether the flood goes over it.
    is_flooded: bool,
}

impl Ground {
    pub fn flat(color: Color32) -> Self {
        Self { color, range: [color; 2], breaks_glass: false, is_flooded: false }
    }

    pub fn under(self, fill: Color32) -> Self {
        Self { color: self.color.blend(fill), range: self.range.map(|color| color.blend(fill)), ..self }
    }

    fn all(self) -> [Color32; 3] {
        [self.color, self.range[0], self.range[1]]
    }

    /// Whether black or white can be read on all of it, and so some shade of every colour.
    fn can_carry_text(self) -> bool {
        color::readable_on(Color32::BLACK, &self.all()).is_some()
    }

    /// The darkest and the lightest there can be in each depth where a cover with these `ends` is
    /// mirrored in a glow of `mid`, which is nowhere stronger than counted here.
    pub fn mirroring(self, mid: Color32, ends: &Ends, strength: f32) -> impl Iterator<Item = [Color32; 3]> + '_ {
        let glow = mid.gamma_multiply(GLOWING / 255.0 * strength);
        let [low, high] = [u8::min, u8::max].map(|pick| self.all().map(|ground| color::each_channel(ground, ground.blend(glow), pick)));
        let mirrored = move |ground: [Color32; 3], color: Color32| ground.map(|ground| ground.blend(color.gamma_multiply(REFLECTED * strength)));
        [low, high].into_iter().chain(ends.iter().flat_map(move |[dark, light]| [mirrored(low, *dark), mirrored(high, *light)]))
    }
}

/// The largest share from 0 to 1, in steps of a twentieth, that `is_fine`.
fn most_of(is_fine: impl Fn(f32) -> bool) -> f32 {
    (0..=20_u8).rev().map(|step| f32::from(step) / 20.0).find(|share| is_fine(*share)).unwrap_or(0.0)
}

/// The reflection of the large cover and the light around it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Mirror {
    /// 1 is as strong as in Glass.
    pub strength: f32,
    /// What there is for the words on it.
    pub ground: Ground,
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
            is_flooded: false,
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

    /// Glass chooses its colours so that they can be read on its own grounds, and keeps them there.
    fn keeps_glass_on(&self, ground: Ground) -> bool {
        self.duo.is_none() && !ground.breaks_glass
    }

    /// Whether this is no ground that Glass itself has text on.
    fn breaks_glass(&self, background: ColorRef) -> bool {
        use Role::{Background, Card, CardHover, CodeGround, Panel, PanelClear, PanelSolid};
        let grounds = [Background, Panel, PanelClear, PanelSolid, Card, CardHover, CodeGround];
        let is_ground = matches!(background.base, ColorName::Role(role) if grounds.contains(&role));
        self.duo.is_none() && (!is_ground || background.opacity < 1.0)
    }

    /// The same look for what is drawn on `ground`.
    pub fn on(self, ground: Ground) -> Self {
        if self.keeps_glass_on(ground) {
            return self;
        }
        let seen = |color| ground.color.blend(color);
        let bare = ground.all();
        let with_cards = [Color32::TRANSPARENT, self.card, self.card_hover].map(|card| bare.map(|ground| ground.blend(card))).concat();
        let legible = |color| {
            let color = seen(color);
            color::readable_on(color, &with_cards).or_else(|| color::readable_on(color, &bare)).unwrap_or(color)
        };
        let [text, text_dim, text_weak, accent] = [self.text, self.text_dim, self.text_weak, self.accent].map(legible);
        let on_accent = accent.blend(self.on_accent);

        // How much of a fill can lie under these texts.
        let share = |fill: Color32, texts: &[Color32]| {
            most_of(|share| {
                let fill = fill.gamma_multiply(share);
                bare.iter().all(|ground| texts.iter().all(|text| color::contrast(*text, ground.blend(fill)) >= color::READABLE))
            })
        };
        let thinned = |fill: Color32, texts: &[Color32]| fill.gamma_multiply(share(fill, texts));
        let all = [text, text_dim, text_weak, accent];
        let main = [text, accent];
        let glare = seen(self.glare);

        let is_light = |ground, text| color::luminance(ground) > color::luminance(text);
        let is_turned = is_light(ground.color, text) != is_light(self.background, self.background.blend(self.text));
        let visible = |line: Color32| {
            if line == Color32::TRANSPARENT {
                return line;
            }
            let needed = if is_turned { SEEN } else { color::contrast(self.background.blend(line), self.background).min(SEEN) };
            let can_be_seen = |line: &Color32| bare.iter().all(|ground| color::contrast(ground.blend(*line), *ground) >= needed);
            let own = color::denser(line, f32::from(line.a()) / 255.0);
            std::iter::once(line).chain(own).chain(color::denser(text, 0.0)).find(can_be_seen).unwrap_or(text)
        };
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
            line: visible(self.line),
            edge: visible(self.edge),
            menu_edge: visible(self.menu_edge),
            glare: color::lerp_color(ground.color, glare, share(glare.gamma_multiply(RAISED), &main)),
            // From here on the controls have to be as careful as in a duo.
            duo: self.duo.or(Some(Duo { dark: ground.color, mid: self.accent, light: text })),
            ..self
        }
    }

    /// The same look where the flood can come, after [`Look::on`]: only `dark`, `light` and what lies between
    /// them, because the flood swaps the two and could not swap anything else.
    pub fn in_flood(self) -> Self {
        let Some(duo) = self.duo.map(Duo::apart) else { return self };
        let background = duo.ground(self.background);
        let [card, card_hover, code_ground, accent_dim, glare] =
            [self.card, self.card_hover, self.code_ground, self.accent_dim, background.blend(self.glare)].map(|fill| duo.on_axis(fill));
        let with_cards = [Color32::TRANSPARENT, card, card_hover].map(|card| background.blend(card));
        let legible = |text, grounds: &[Color32]| {
            let on_the_first = || duo.readable_on_both_sides(text, &grounds[..1]);
            duo.readable_on_both_sides(text, grounds).or_else(on_the_first).unwrap_or_else(|| duo.further_from(grounds[0]))
        };
        let [text, text_dim, text_weak, accent, danger, warn, ok] =
            [self.text, self.text_dim, self.text_weak, self.accent, duo.light, duo.light, duo.light].map(|text| legible(text, &with_cards));
        let [on_accent, sign_in_text] = [self.on_accent, self.sign_in_text].map(|text| legible(text, &[accent]));
        let carries = |ground: Color32, texts: &[Color32]| texts.iter().all(|text| duo.is_readable_on_both_sides(*text, ground));
        let thinned = |fill: Color32, texts: &[Color32]| {
            fill.gamma_multiply(most_of(|share| carries(background.blend(fill.gamma_multiply(share)), texts)))
        };
        let all = [text, text_dim, text_weak, accent, danger, warn, ok];
        let main = [text, accent];
        let glare_at = |share: f32| color::lerp_color(background, glare, share);
        Self {
            background,
            on_accent,
            text,
            text_dim,
            text_weak,
            card: thinned(card, &all),
            card_hover: thinned(card_hover, &all),
            line: duo.on_axis(self.line),
            edge: duo.on_axis(self.edge),
            glare: glare_at(most_of(|share| carries(color::lerp_color(background, glare_at(share), RAISED), &main))),
            accent,
            accent_dim: thinned(accent_dim, &main),
            panel: duo.on_axis(self.panel),
            panel_clear: duo.on_axis(self.panel_clear),
            panel_solid: duo.ground(self.panel_solid),
            danger,
            warn,
            ok,
            menu_edge: duo.on_axis(self.menu_edge),
            code_ground: thinned(code_ground, &all),
            sign_in_text,
            duo: Some(Duo { mid: duo.on_axis(duo.mid), ..duo }),
            is_flooded: true,
            ..self
        }
    }

    /// The look for an element on `ground` that has a `color` of its own.
    pub fn element(self, color: Option<ColorRef>, ground: Ground) -> Self {
        let Some(color) = color else { return self.on(ground) };
        let keeps_glass = self.keeps_glass_on(ground);
        let is_role_of_glass = keeps_glass && matches!(color.base, ColorName::Role(_)) && color.opacity >= 1.0;
        let seen = if keeps_glass { [ground.color; 3] } else { ground.all() };
        let legible = |text| if is_role_of_glass { text } else { color::readable_on(text, &seen).unwrap_or(text) };
        let text = legible(ground.color.blend(self.color(color)));
        let text_dim = legible(ground.color.blend(text.gamma_multiply(0.7)));
        Self { text, text_dim, ..self }.on(ground)
    }

    /// `background` as opaque as the text on it needs, and what there is with it.
    fn fill_on(&self, background: ColorRef, ground: Ground) -> (Color32, Ground) {
        let fill = self.color(background);
        if let Some(duo) = self.duo.filter(|_| ground.is_flooded).map(Duo::apart) {
            let fill = duo.on_axis(fill);
            let own = ground.under(fill);
            let color = duo.ground(own.color);
            return if color == own.color { (fill, own) } else { (color, ground.under(color)) };
        }
        let breaks_glass = (self.breaks_glass(background) && fill != Color32::TRANSPARENT) || (ground.breaks_glass && !fill.is_opaque());
        let ground = Ground { breaks_glass, ..ground };
        if self.keeps_glass_on(ground) {
            return (fill, ground.under(fill));
        }
        let fills = std::iter::once(fill).chain(color::denser(fill, f32::from(fill.a()) / 255.0));
        let mut grounds = fills.map(|fill| (fill, ground.under(fill)));
        grounds.find(|(_, ground)| ground.can_carry_text()).unwrap_or((fill, ground.under(fill)))
    }

    /// A strong fill under the pointer: lighter by `share`, or in a duo closer to the ground, because
    /// its fills can be as light as the glare already.
    pub fn lit(&self, fill: Color32, share: f32) -> Color32 {
        color::lerp_color(fill, if self.duo.is_some() { self.background } else { self.glare }, share)
    }

    /// `color` where it can be read on `fill`.
    pub fn ink(&self, color: Color32, fill: Color32) -> Color32 {
        match self.duo.filter(|_| self.is_flooded) {
            Some(duo) => kept(|kept| &mut kept.flooded_inks, (duo, [color, fill]), || {
                duo.readable_on_both_sides(color, &[fill]).unwrap_or_else(|| duo.further_from(fill))
            }),
            None => self.ink_on_cover(color, fill),
        }
    }

    /// The same on a cover, which the flood leaves as it is.
    pub fn ink_on_cover(&self, color: Color32, fill: Color32) -> Color32 {
        if self.duo.is_some() { kept(|kept| &mut kept.inks, [color, fill], || color::readable(color, fill)) } else { color }
    }

    /// The window behind everything else.
    fn ground(&self, background: Background) -> Ground {
        match background {
            Background::Color(color) => {
                Ground { breaks_glass: self.breaks_glass(color), ..Ground::flat(self.background.blend(self.color(color))) }
            }
            Background::Flood => Ground { is_flooded: true, ..Ground::flat(self.duo.map_or(self.background, |duo| duo.dark)) },
            Background::Cover | Background::Fluid => self.veiled(if self.duo.is_some() { self.veil() } else { glass_veil() }),
        }
    }

    fn veiled(&self, veil: Color32) -> Ground {
        let range = [Color32::BLACK, Color32::WHITE].map(|wall| wall.blend(veil));
        Ground { range, ..Ground::flat(self.background) }
    }

    /// What lies over the wallpaper of a duo: as thin as text on it allows, whatever the wallpaper is.
    fn veil(&self) -> Color32 {
        let veils = [0.8, 0.85, 0.9, 0.95].map(|opacity| self.background.gamma_multiply(opacity));
        veils.into_iter().find(|veil| self.veiled(*veil).can_carry_text()).unwrap_or(self.background)
    }

    /// The reflection of a cover with these `ends`: as strong as in Glass looks, but no stronger than
    /// the words on it allow.
    fn mirror(&self, ground: Ground, ends: &Ends) -> Mirror {
        if self.keeps_glass_on(ground) {
            return Mirror { strength: 1.0, ground };
        }
        let mid = self.duo.map_or(self.accent, |duo| duo.mid);
        let mirror = (1..=20_u8).rev().map(|step| f32::from(step) / 20.0).find_map(|strength| {
            let seen: Vec<_> = ground.mirroring(mid, ends, strength).collect();
            if seen.iter().any(|seen| color::contrast(seen[0], ground.color) > MIRRORED) {
                return None;
            }
            let mut by_lightness: Vec<_> = seen.concat().into_iter().map(|seen| (color::luminance(seen), seen)).collect();
            by_lightness.sort_by(|a, b| a.0.total_cmp(&b.0));
            let range = [by_lightness.first()?.1, by_lightness.last()?.1];
            Some(Mirror { strength, ground: Ground { range, ..ground } }).filter(|mirror| mirror.ground.can_carry_text())
        });
        mirror.unwrap_or(Mirror { strength: 0.0, ground })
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

    /// The corners of what is a circle in Glass, `radius` large.
    pub fn disc(&self, radius: f32) -> CornerRadius {
        CornerRadius::from(radius * (self.radius / 16.0).min(1.0))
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
    static KEPT: RefCell<Kept> = RefCell::default();
}

/// The look to draw with now. It changes with the song, so it is not kept between frames.
pub fn look() -> Look {
    CURRENT.get()
}

/// The look as the theme has it, whatever is drawn now and on what.
pub fn file_look() -> Look {
    FILE.get()
}

/// What was worked out for the look of the file, so that a frame like the one before has nothing to do.
#[derive(Default)]
struct Kept {
    elements: Vec<((Option<ColorRef>, Ground), Look)>,
    fills: Vec<((ColorRef, Ground), (Color32, Ground))>,
    windows: Vec<(Background, Ground)>,
    veils: Vec<((), Color32)>,
    mirrors: Vec<((Ground, Ends), Mirror)>,
    inks: Vec<([Color32; 2], Color32)>,
    flooded_inks: Vec<((Duo, [Color32; 2]), Color32)>,
}

/// Of each kind. Only what changes in every frame, such as a control under the pointer, gets there.
const KEPT_AT_MOST: usize = 128;

fn kept<K: PartialEq, V: Copy>(list: impl Fn(&mut Kept) -> &mut Vec<(K, V)>, key: K, work_out: impl FnOnce() -> V) -> V {
    let known = KEPT.with_borrow_mut(|kept| list(kept).iter().find(|(known, _)| *known == key).map(|(_, value)| *value));
    known.unwrap_or_else(|| {
        let value = work_out();
        KEPT.with_borrow_mut(|kept| {
            let list = list(kept);
            if list.len() == KEPT_AT_MOST {
                list.clear();
            }
            list.push((key, value));
        });
        value
    })
}

/// The look for an element on `ground`, with a `color` of its own or without.
pub fn element_look(color: Option<ColorRef>, ground: Ground) -> Look {
    kept(|kept| &mut kept.elements, (color, ground), || {
        let own = file_look().element(color, ground);
        if ground.is_flooded { own.in_flood() } else { own }
    })
}

/// The edge of a background, which can have a `color` of its own.
pub fn edge_on(color: Option<ColorRef>, ground: Ground) -> Color32 {
    let look = element_look(None, ground);
    let Some(own) = color.map(|color| file_look().color(color)) else { return look.edge };
    look.duo.filter(|_| ground.is_flooded).map_or(own, |duo| duo.on_axis(own))
}

/// The look for menus and dialogs.
pub fn popup_look() -> Look {
    element_look(None, Ground::flat(file_look().panel_solid))
}

/// What a background is painted with on `ground`, and what there is then.
pub fn fill_on(background: ColorRef, ground: Ground) -> (Color32, Ground) {
    kept(|kept| &mut kept.fills, (background, ground), || file_look().fill_on(background, ground))
}

/// What the window behind everything else can look like.
pub fn window_ground(background: Background) -> Ground {
    kept(|kept| &mut kept.windows, background, || file_look().ground(background))
}

/// What lies over the wallpaper of Glass.
pub fn glass_veil() -> Color32 {
    Color32::from_rgba_unmultiplied(9, 10, 16, 105)
}

/// What lies over the wallpaper of a duo.
pub fn veil() -> Color32 {
    kept(|kept| &mut kept.veils, (), || file_look().veil())
}

/// The reflection on `ground` of a cover with these `ends`.
pub fn mirror(ground: Ground, ends: Ends) -> Mirror {
    kept(|kept| &mut kept.mirrors, (ground, ends), || file_look().mirror(ground, &ends))
}

pub fn set_look(look: Look) {
    FILE.set(look);
    KEPT.take();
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
    use super::color::CoverColors;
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

    fn all_roles(look: &Look) -> impl Iterator<Item = (&'static str, Color32)> + '_ {
        Role::WORDS.iter().map(|(name, role)| (*name, look.role(*role)))
    }

    #[test]
    fn every_colour_of_a_flooded_look_lies_between_the_two() {
        let mut next = color::tests::colours(13);
        for duo in color::tests::duos() {
            let mut any = || {
                let [color, by] = [next(), next()];
                let base = match by.r() % 5 {
                    0 => ColorName::Shade(Shade::Dark),
                    1 => ColorName::Shade(Shade::Mid),
                    2 => ColorName::Shade(Shade::Light),
                    _ => ColorName::Hex(color),
                };
                ColorRef { base, opacity: if by.b() < 100 { 1.0 } else { f32::from(by.g()) / 255.0 } }
            };
            let roles: Roles = Role::WORDS.iter().map(|(_, role)| (*role, any())).filter(|(_, color)| color.opacity > 0.3).collect();
            let file = Look::duo(duo, &roles, &SHAPE);
            let own_ground = Ground::flat(file.background).under(file.panel);
            for look in [file, file.on(Ground::flat(duo.dark)), file.on(own_ground), file.element(Some(any()), own_ground)] {
                let flooded = look.in_flood();
                let two = flooded.duo.unwrap();
                assert_eq!(two.dark, look.duo.unwrap().dark);
                assert!(color::contrast(two.dark, two.light) >= color::READABLE, "{two:?}");
                for (name, color) in all_roles(&flooded).chain([("mid", two.mid)]) {
                    let seen = two.dark.blend(color);
                    let beside = color::tests::beside(two, seen);
                    assert!(beside <= 2.0, "{name} {color:?} is {beside} beside the line of {two:?}");
                }
                for (name, color) in [("danger", flooded.danger), ("warn", flooded.warn), ("ok", flooded.ok)] {
                    assert!(flooded.background != two.dark || color == two.light, "{name}");
                }
                assert_eq!([flooded.radius, flooded.gap, flooded.border], [look.radius, look.gap, look.border]);
            }
        }
    }

    #[test]
    fn text_in_the_flood_can_be_read_before_and_behind_the_front() {
        for duo in color::tests::duos() {
            let l = Look::duo(duo, &vec![(Role::TextWeak, shade(Shade::Light, 0.2)), (Role::Accent, hex(Color32::RED))], &SHAPE).on(Ground::flat(duo.dark)).in_flood();
            let two = l.duo.unwrap();
            let on_ground = texts(&l).map(|(name, text)| (name, text, l.background));
            for (name, text, ground) in on_ground.into_iter().chain([("on accent", l.on_accent, l.accent), ("sign in", l.sign_in_text, l.accent)]) {
                let lower = lower_contrast(two, text, ground);
                assert!(lower >= color::READABLE, "{name} {lower} {text:?} on {ground:?} in {two:?}");
            }
        }
    }

    /// The contrast on the side of the front where it is lower.
    fn lower_contrast(duo: Duo, text: Color32, ground: Color32) -> f32 {
        let [other_text, other_ground] = [text, ground].map(|color| color::tests::swapped(duo, color));
        color::contrast(text, ground).min(color::contrast(other_text, other_ground))
    }

    /// The lowest contrast of all that is written with a flooded look.
    fn lowest_contrast(l: &Look) -> f32 {
        let duo = l.duo.unwrap();
        let on = |fill: Color32| l.background.blend(fill);
        let anywhere = [Color32::TRANSPARENT, l.card, l.card_hover, l.code_ground].map(on);
        let main = [on(l.accent_dim), color::lerp_color(l.background, l.glare, RAISED)];
        texts(l).iter().flat_map(|(_, text)| anywhere.map(|ground| (*text, ground)))
            .chain([l.text, l.accent].into_iter().flat_map(|text| main.map(|ground| (text, ground))))
            .chain([l.on_accent, l.sign_in_text].map(|text| (text, l.accent)))
            .map(|(text, ground)| lower_contrast(duo, text, ground))
            .fold(f32::INFINITY, f32::min)
    }

    #[test]
    fn text_on_fills_in_the_flood_can_be_read_on_both_sides() {
        let duos = color::tests::duos();
        let mut next = color::tests::colours(14);
        let fills = [("mid 40%", Shade::Mid, 0.4), ("mid", Shade::Mid, 1.0), ("light 30%", Shade::Light, 0.3), ("light", Shade::Light, 1.0)];
        let fills = fills.map(|(name, base, opacity)| (name, Some(shade(base, opacity))));
        let mut unreadable = Vec::new();
        for (name, fill) in fills.into_iter().chain([("any colour", None), ("any colour 50%", None)]) {
            let opacity = if name.ends_with('%') { 0.5 } else { 1.0 };
            let mut lowest = [Vec::new(), Vec::new(), Vec::new()];
            for duo in &duos {
                let fill = fill.unwrap_or_else(|| ColorRef { base: ColorName::Hex(next()), opacity });
                with_file(Look::duo(*duo, &vec![], &SHAPE), || {
                    let (_, panel) = fill_on(fill, window_ground(Background::Flood));
                    let (_, inner) = fill_on(fill, panel);
                    lowest[0].push(lowest_contrast(&element_look(None, panel).in_flood()));
                    lowest[1].push(lowest_contrast(&element_look(None, inner).in_flood()));
                });
                let cards = vec![(Role::Card, fill), (Role::CardHover, fill), (Role::CodeGround, fill), (Role::AccentDim, fill)];
                lowest[2].push(lowest_contrast(&Look::duo(*duo, &cards, &SHAPE).on(Ground::flat(duo.dark)).in_flood()));
            }
            for (place, lowest) in ["as a panel", "in such a panel", "as a card"].iter().zip(lowest) {
                let below = lowest.iter().filter(|contrast| **contrast < color::READABLE).count();
                if below > 0 {
                    let least = lowest.iter().copied().fold(f32::INFINITY, f32::min);
                    unreadable.push(format!("{name} {place}: {below} of {}, lowest {least:.2}", lowest.len()));
                }
            }
        }
        assert!(unreadable.is_empty(), "{unreadable:#?}");
    }

    #[test]
    fn a_panel_in_the_flood_is_painted_with_the_ground_of_its_text() {
        let fills = [shade(Shade::Mid, 0.4), shade(Shade::Mid, 1.0), shade(Shade::Light, 0.3), hex(Color32::RED), ColorRef { base: ColorName::Hex(Color32::GREEN), opacity: 0.5 }];
        for duo in color::tests::duos() {
            with_file(Look::duo(duo, &vec![(Role::Background, hex(Color32::BLUE))], &SHAPE), || {
                let window = window_ground(Background::Flood);
                assert_eq!(window.color, duo.dark, "the flood itself, whatever the role says");
                for fill in fills {
                    let (painted, ground) = fill_on(fill, window);
                    assert_eq!(window.color.blend(painted), ground.color);
                    let l = element_look(None, ground).in_flood();
                    assert_eq!([l.background, l.panel_solid], [ground.color; 2], "{fill:?} in {duo:?}");
                    let beside = color::tests::beside(l.duo.unwrap(), ground.color);
                    assert!(beside <= 1.5, "{fill:?} is {beside} beside the line of {duo:?}");
                }
            });
        }
        with_file(Look::duo(VIOLET, &vec![], &SHAPE), || {
            let thin = shade(Shade::Light, 0.05);
            assert_eq!(fill_on(thin, window_ground(Background::Flood)).0, VIOLET.light.gamma_multiply(0.05), "it can stay as it is");
        });
    }

    #[test]
    fn what_is_chosen_while_drawing_in_the_flood_lies_between_the_two() {
        let mut next = color::tests::colours(14);
        for duo in color::tests::duos().into_iter().step_by(23) {
            with_file(Look::duo(duo, &Roles::new(), &SHAPE), || {
                let l = element_look(None, window_ground(Background::Flood));
                assert!(l.is_flooded && !popup_look().is_flooded);
                let own = l.duo.unwrap();
                let fills = [0.0, 0.3, 0.5, 0.7, 1.0].map(|share| color::lerp_color(own.dark, own.light, share));
                for fill in fills.into_iter().chain([l.background.blend(l.accent_dim), l.lit(l.accent, 0.25)]) {
                    for color in [l.text, l.accent, l.on_accent, next()] {
                        let ink = l.ink(color, fill);
                        assert!(color::tests::beside(own, ink) <= 1.0, "{ink:?} on {fill:?} in {own:?}");
                        let best = [own.dark, own.light].map(|end| color::contrast(end, fill)).into_iter().fold(0.0, f32::max);
                        assert!(color::contrast(ink, fill) >= color::READABLE.min(best) - 0.1, "{ink:?} on {fill:?} in {own:?}");
                    }
                }
                let cover = next();
                assert!(color::contrast(l.ink_on_cover(l.accent, cover), cover) >= color::READABLE);
            });
        }
    }

    #[test]
    fn a_duo_of_a_flood_keeps_what_fits_already() {
        let file = Look::duo(VIOLET, &vec![], &SHAPE).on(Ground::flat(VIOLET.dark));
        let l = file.in_flood();
        assert_eq!([l.background, l.text, l.accent], [VIOLET.dark, VIOLET.light, VIOLET.light]);
        assert!(color::contrast(l.text_weak, VIOLET.dark) > color::contrast(file.text_weak, VIOLET.dark), "it was too weak behind the front");
        for ((name, before), (_, after)) in all_roles(&file).zip(all_roles(&l)).filter(|((name, _), _)| !["text_weak", "danger", "warn", "ok"].contains(name)) {
            let [before, after] = [before, after].map(|color| VIOLET.dark.blend(color).to_array().map(i16::from));
            assert!(before.iter().zip(after).all(|(before, after)| (before - after).abs() <= 2), "{name}: {before:?} became {after:?}");
        }
        assert_eq!(l.in_flood(), l);
        let glass = Look::glass(Song::default());
        assert_eq!(glass.in_flood(), glass);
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

    /// With `look` as the look of the file.
    fn with_file<R>(look: Look, f: impl FnOnce() -> R) -> R {
        set_look(look);
        let result = f();
        set_look(Look::glass(Song::default()));
        result
    }

    #[test]
    fn a_background_gets_as_opaque_as_text_needs() {
        let fill = |color, opacity| ColorRef { base: ColorName::Hex(color), opacity };
        let fills = [
            (VIOLET, fill(Color32::WHITE, 0.3)), (VIOLET, fill(Color32::WHITE, 0.4)), (VIOLET, fill(Color32::from_gray(0x88), 0.8)),
            (PAPER, fill(Color32::BLACK, 0.4)), (PAPER, fill(Color32::BLACK, 0.5)),
        ];
        for (duo, fill) in fills {
            with_file(Look::duo(duo, &vec![], &SHAPE), || {
                let window = window_ground(Background::Cover);
                let (painted, ground) = fill_on(fill, window);
                assert_eq!(ground, window.under(painted), "what is painted is what is judged");
                for color in [None, Some(hex(Color32::from_rgb(200, 60, 60)))] {
                    for (name, text) in texts(&element_look(color, ground)) {
                        for seen in [ground.color, ground.range[0], ground.range[1]] {
                            assert!(color::contrast(text, seen) >= 4.5, "{name} {text:?} on {seen:?}, {fill:?}");
                        }
                    }
                }
            });
        }
        with_file(Look::duo(VIOLET, &vec![], &SHAPE), || {
            let thin = fill(VIOLET.dark, 0.6);
            assert_eq!(fill_on(thin, window_ground(Background::Cover)).0, VIOLET.dark.gamma_multiply(0.6), "no more than it needs");
        });
    }

    #[test]
    fn lines_can_be_seen_on_every_ground() {
        let on_its_own = |look: &Look| color::contrast(look.background.blend(look.line), look.background);
        for (duo, other) in [(VIOLET, PAPER.dark), (PAPER, VIOLET.dark)] {
            let file = Look::duo(duo, &vec![], &SHAPE);
            for (ground, needed) in [(other, SEEN), (Color32::from_gray(if duo == VIOLET { 80 } else { 170 }), on_its_own(&file))] {
                let l = file.on(Ground::flat(ground));
                for (name, line) in [("line", l.line), ("edge", l.edge), ("menu edge", l.menu_edge)] {
                    let contrast = color::contrast(ground.blend(line), ground);
                    assert!(contrast >= needed, "{name} {line:?} on {ground:?}: {contrast} of {needed}");
                }
            }
            let own = file.on(Ground::flat(duo.dark));
            assert_eq!([own.line, own.edge, own.menu_edge], [file.line, file.edge, file.menu_edge], "on the file's own ground");
        }
        let hidden = Look::duo(VIOLET, &vec![(Role::Edge, shade(Shade::Light, 0.0))], &SHAPE);
        assert_eq!(hidden.on(Ground::flat(PAPER.dark)).edge, Color32::TRANSPARENT);
    }

    #[test]
    fn words_can_be_read_on_the_reflection_of_a_cover() {
        let covers = [[Color32::BLACK, Color32::WHITE], [Color32::from_gray(20), Color32::from_rgb(190, 150, 90)], [Color32::from_rgb(200, 190, 60), Color32::WHITE], [Color32::BLACK; 2]];
        let duos = (0..=255).step_by(5).map(|grey| Duo { dark: Color32::from_gray(grey), ..VIOLET }).chain([PAPER]);
        for duo in duos {
            with_file(Look::duo(duo, &vec![], &SHAPE), || {
                for (ground, cover) in [Ground::flat(duo.dark), window_ground(Background::Cover)].into_iter().flat_map(|ground| covers.map(|cover| (ground, cover))) {
                    let ends = color::ends_between(cover);
                    let Mirror { strength, ground: below } = mirror(ground, ends);
                    for color in [None, Some(hex(Color32::from_rgb(200, 60, 60)))] {
                        for (name, text) in texts(&element_look(color, below)) {
                            for seen in ground.mirroring(duo.mid, &ends, strength).flatten() {
                                assert!(color::contrast(text, seen) >= 4.5, "{name} {text:?} on {seen:?}, {strength} of {cover:?} on {ground:?}");
                            }
                        }
                    }
                }
            });
        }
    }

    /// A colour of the cover as the shaders in `cover3d` show it `far` below the cover.
    fn mirrored(color: [f32; 3], far: f32, strength: f32) -> Color32 {
        let grey = color[0] * 0.3 + color[1] * 0.6 + color[2] * 0.1;
        let tint = [0.02, 0.025, 0.04].map(|tint| tint * (1.0 - far) * 255.0);
        let [r, g, b] = [0, 1, 2].map(|i| ((color[i] * 0.75 + grey * 0.25) * 0.95 + tint[i]).min(255.0) as u8);
        Color32::from_rgb(r, g, b).gamma_multiply(color::mirror_fade(far) * REFLECTED * strength)
    }

    /// Covers of two flat colours, one above the other.
    #[test]
    fn words_can_be_read_on_every_spot_of_a_reflection() {
        const SIZE: usize = 64;
        let levels = [20, 130, 240];
        let colors: Vec<[u8; 3]> = levels.iter().flat_map(|r| levels.iter().flat_map(move |g| levels.map(|b| [*r, *g, b]))).collect();
        let (mut covers, mut wrong, mut worst) = (0, 0, (f32::MAX, String::new()));
        let pairs = colors.iter().flat_map(|bottom| colors.iter().map(move |top| (*bottom, *top))).filter(|(bottom, top)| bottom != top);
        for ((bottom, top), height) in pairs.flat_map(|pair| [4, 9, 13, 20].map(|height| (pair, height))) {
            let row = |y: usize| if SIZE - y <= height { bottom } else { top };
            let pixels: Vec<u8> = (0..SIZE * SIZE).flat_map(|at| { let [r, g, b] = row(at / SIZE); [r, g, b, 255] }).collect();
            let cover = CoverColors::from_rgba(&pixels, SIZE, SIZE);
            covers += 1;
            let blurred = |far: f32| {
                let blur = 0.003 + far * 0.05;
                let rows = [-blur, 0.0, blur].map(|by| row((((1.0 - far - by) * SIZE as f32) as usize).min(SIZE - 1)));
                [0, 1, 2].map(|i| rows.iter().map(|row| f32::from(row[i])).sum::<f32>() / 3.0)
            };
            for duo in color::duo_for(cover.palette).into_iter().chain([VIOLET, PAPER]) {
                let lowest = with_file(Look::duo(duo, &vec![], &SHAPE), || {
                    let mut lowest = (f32::MAX, String::new());
                    for ground in [Ground::flat(duo.dark), window_ground(Background::Cover)] {
                        let Mirror { strength, ground: below } = mirror(ground, cover.ends);
                        let look = element_look(None, below);
                        let glow = duo.mid.gamma_multiply(GLOWING / 255.0 * strength);
                        for far in (0..18).map(|step| step as f32 / 40.0) {
                            let spot = mirrored(blurred(far), far, strength);
                            for seen in ground.all().iter().flat_map(|bare| [*bare, bare.blend(glow)]).map(|under| under.blend(spot)) {
                                let contrast = color::contrast(look.text, seen).min(color::contrast(look.text_dim, seen));
                                if contrast < lowest.0 {
                                    lowest = (contrast, format!("{bottom:?} below {top:?} from {height}: {seen:?} at {far} of {ground:?}, strength {strength}"));
                                }
                            }
                        }
                    }
                    lowest
                });
                wrong += usize::from(lowest.0 < 4.4);
                if lowest.0 < worst.0 {
                    worst = lowest;
                }
            }
        }
        assert_eq!(wrong, 0, "of {covers} covers in three themes; the worst is {worst:?}");
    }

    #[test]
    fn a_dark_duo_mirrors_the_cover_about_as_much_as_glass() {
        let ends = color::ends_between([Color32::from_gray(20), Color32::from_rgb(190, 150, 90)]);
        with_file(Look::duo(VIOLET, &vec![], &SHAPE), || {
            for ground in [Ground::flat(VIOLET.dark), window_ground(Background::Cover)] {
                let seen = ground.mirroring(VIOLET.mid, &ends, mirror(ground, ends).strength);
                let most = seen.map(|seen| color::contrast(seen[0], ground.color)).fold(0.0, f32::max);
                assert!(most >= 2.0, "{most} on {ground:?}");
            }
        });
        let glass = Ground::flat(Look::glass(Song::default()).background);
        assert_eq!(mirror(glass, color::any_cover()), Mirror { strength: 1.0, ground: glass });
    }

    #[test]
    fn what_is_kept_stays_small_and_goes_with_the_look() {
        let count = || KEPT.with_borrow(|kept| kept.elements.len() + kept.fills.len() + kept.windows.len() + kept.veils.len() + kept.mirrors.len() + kept.inks.len());
        let file = |step: u8| Look::duo(Duo { mid: Color32::from_gray(step), ..VIOLET }, &vec![], &SHAPE);
        for step in 0..=255 {
            set_look(file(step));
            let (_, ground) = fill_on(shade(Shade::Mid, 0.5), window_ground(Background::Cover));
            element_look(None, ground);
        }
        assert!(count() < 10, "{} while the colours glide", count());
        assert_eq!(fill_on(shade(Shade::Mid, 1.0), window_ground(Background::Cover)).0, Color32::from_gray(255), "of the look that is set now");
        for (r, g) in (0..=255).flat_map(|r| (0..4).map(move |g| (r, g))) {
            element_look(None, Ground::flat(Color32::from_rgb(r, g, 0)));
            look().ink(Color32::from_rgb(r, g, 0), Color32::BLACK);
        }
        assert!(count() <= 6 * KEPT_AT_MOST, "{}", count());
        set_look(Look::glass(Song::default()));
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
    fn glass_can_be_read_on_a_ground_of_the_file() {
        let role = |role, opacity| ColorRef { base: ColorName::Role(role), opacity };
        let white = |opacity| ColorRef { base: ColorName::Hex(Color32::WHITE), opacity };
        for song in [Song::default(), Song { light: 1.0, accent: Color32::from_rgb(255, 230, 0), ..Song::default() }] {
            with_file(Look::glass(song), || {
                let wall = window_ground(Background::Cover);
                let panel = fill_on(role(Role::Panel, 1.0), wall).1;
                let of_the_file = [
                    window_ground(Background::Color(white(1.0))),
                    fill_on(white(1.0), wall).1,
                    fill_on(white(0.3), wall).1,
                    fill_on(white(0.3), panel).1,
                    fill_on(hex(Color32::from_gray(0x80)), panel).1,
                    fill_on(role(Role::Text, 0.9), wall).1,
                    fill_on(role(Role::Accent, 1.0), wall).1,
                    fill_on(role(Role::Glare, 1.0), panel).1,
                    fill_on(role(Role::Text, 1.0), panel).1,
                    fill_on(role(Role::Danger, 1.0), wall).1,
                    fill_on(role(Role::AccentDim, 1.0), wall).1,
                    window_ground(Background::Color(role(Role::Warn, 1.0))),
                    fill_on(role(Role::PanelClear, 1.0), fill_on(white(1.0), wall).1).1,
                ];
                for (at, ground) in of_the_file.into_iter().enumerate() {
                    for color in [None, Some(role(Role::Accent, 1.0)), Some(hex(Color32::from_rgb(200, 60, 60)))] {
                        let l = element_look(color, ground);
                        for (name, text) in texts(&l) {
                            for seen in ground.all() {
                                assert!(color::contrast(text, seen) >= 4.5, "{at}: {name} {text:?} on {seen:?}, {color:?}");
                            }
                        }
                        assert!(color::contrast(ground.color.blend(l.line), ground.color) >= 1.2, "{at}: {:?}", l.line);
                    }
                }
            });
        }
    }

    #[test]
    fn glass_stays_as_it_is_on_its_own_grounds() {
        let glass = Look::glass(Song::default());
        with_file(glass, || {
            for background in [Background::Cover, Background::Fluid, Background::Color(ColorRef { base: ColorName::Role(Role::Background), opacity: 1.0 })] {
                let wall = window_ground(background);
                let before = color::COMPARED.get();
                assert_eq!(element_look(None, wall), glass);
                for role in [Role::Background, Role::Panel, Role::PanelClear, Role::PanelSolid, Role::Card, Role::CardHover, Role::CodeGround] {
                    let (fill, ground) = fill_on(ColorRef { base: ColorName::Role(role), opacity: 1.0 }, wall);
                    assert_eq!((fill, element_look(None, ground)), (glass.role(role), glass), "{role:?}");
                }
                for (name, role) in Role::WORDS {
                    let color = ColorRef { base: ColorName::Role(*role), opacity: 1.0 };
                    assert_eq!(element_look(Some(color), wall).text, glass.background.blend(glass.role(*role)), "{name} as the colour of a text");
                }
                assert_eq!(color::COMPARED.get(), before, "nothing to work out");
                let nothing = ColorRef { base: ColorName::Hex(Color32::WHITE), opacity: 0.0 };
                assert_eq!(fill_on(nothing, wall), (Color32::TRANSPARENT, wall));
                let white = fill_on(hex(Color32::WHITE), wall).1;
                let menu = fill_on(ColorRef { base: ColorName::Role(Role::PanelSolid), opacity: 1.0 }, white).1;
                assert_eq!(element_look(None, menu), glass, "an opaque panel hides the ground of the file");
            }
            assert_eq!(popup_look(), glass);
        });
    }

    #[test]
    fn an_elements_colour_can_be_read_too() {
        for look in [Look::glass(Song::default()), Look::duo(VIOLET, &vec![], &SHAPE)] {
            let ground = Ground::flat(look.background);
            for color in [(40, 0, 0), (0x66, 0, 0), (0xaa, 0x33, 0x33), (0, 0, 255)] {
                let l = look.element(Some(hex(Color32::from_rgb(color.0, color.1, color.2))), ground);
                for text in [l.text, l.text_dim] {
                    assert!(color::contrast(text, look.background) >= 4.5, "{text:?} of {color:?}, {:?}", look.duo);
                }
            }
            let red = Color32::from_rgb(255, 120, 120);
            let l = look.element(Some(hex(red)), ground);
            assert_eq!(l.text, red);
            assert!(color::contrast(l.text_dim, look.background) >= 4.5 && l.text_dim.r() > l.text_dim.b(), "{:?}", l.text_dim);
        }
        let glass = Look::glass(Song::default());
        let l = glass.element(Some(hex(Color32::WHITE)), Ground::flat(glass.background));
        assert_eq!(l.text_dim, glass.background.blend(Color32::WHITE.gamma_multiply(0.7)), "what can be read stays");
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
