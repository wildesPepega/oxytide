use std::sync::LazyLock;

use eframe::egui::Color32;

use super::{Song, MIRROR_CURVE, MIRROR_DEPTH};

pub const DEFAULT_ACCENT: Color32 = Color32::from_rgb(166, 227, 161); // green
pub(super) const DEFAULT_TINT: Color32 = Color32::from_rgb(17, 18, 28);
/// Below this saturation a colour is a grey.
const GREY: f32 = 0.22;

/// Translucent colour, usable in `const` (premultiplies by hand).
pub const fn glass(alpha: u8, r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgba_premultiplied(
        (r as u32 * alpha as u32 / 255) as u8,
        (g as u32 * alpha as u32 / 255) as u8,
        (b as u32 * alpha as u32 / 255) as u8,
        alpha,
    )
}

#[allow(clippy::float_cmp, reason = "the largest channel is one of them, exactly")]
pub fn to_hsl(c: Color32) -> (f32, f32, f32) {
    let (r, g, b) = (f32::from(c.r()) / 255.0, f32::from(c.g()) / 255.0, f32::from(c.b()) / 255.0);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let l = f32::midpoint(mx, mn);
    if (mx - mn).abs() < 1e-6 {
        return (0.0, 0.0, l);
    }
    let d = mx - mn;
    let s = if l > 0.5 { d / (2.0 - mx - mn) } else { d / (mx + mn) };
    let h = if mx == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if mx == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

pub fn from_hsl(h: f32, s: f32, l: f32) -> Color32 {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h.rem_euclid(1.0) * 6.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h.rem_euclid(1.0) * 6.0) as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    Color32::from_rgb(((r + m) * 255.0).round() as u8, ((g + m) * 255.0).round() as u8, ((b + m) * 255.0).round() as u8)
}

/// WCAG relative luminance.
pub fn luminance(c: Color32) -> f32 {
    static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
        std::array::from_fn(|v| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        })
    });
    let lin = |v: u8| LINEAR[usize::from(v)];
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// The lower or the higher value of each channel, by `pick`.
pub fn each_channel(a: Color32, b: Color32, pick: fn(u8, u8) -> u8) -> Color32 {
    let ([r, g, b, a], [r2, g2, b2, a2]) = (a.to_array(), b.to_array());
    Color32::from_rgba_premultiplied(pick(r, r2), pick(g, g2), pick(b, b2), pick(a, a2))
}

#[cfg(test)]
thread_local! {
    /// How often this thread has compared two colours.
    pub static COMPARED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// WCAG contrast ratio of two colours.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    #[cfg(test)]
    COMPARED.set(COMPARED.get() + 1);
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The theme for a cover with these (vivid) colours. Covers that are grey, or
/// whose colours would not read on the dark glass, fall back to the default
/// accent; bright covers get more opaque panels so the text stays readable.
pub fn theme_for(palette: [Color32; 3]) -> Song {
    let default = Song::default();
    // the colour with the most character: saturated, and not at the extremes of lightness
    let score = |c: Color32| {
        let (_, s, l) = to_hsl(c);
        s * (1.0 - (l - 0.55).abs() * 1.2).max(0.0)
    };
    let best = palette.iter().copied().max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap_or(DEFAULT_ACCENT);
    let (h, s, _) = to_hsl(best);
    // brightness of the backdrop the palette would give
    let mean = palette.iter().map(|c| luminance(*c)).sum::<f32>() / 3.0;
    let light = ((mean - 0.18) / 0.45).clamp(0.0, 1.0);
    if s < GREY {
        // a grey or washed-out cover: nothing to follow
        return Song { light, ..default };
    }
    // a hint of the cover's hue in the glass, kept very dark
    let tint = from_hsl(h, (s * 0.6).clamp(0.25, 0.5), 0.115);
    // lively but readable: a fixed saturation and lightness band, brightened until the
    // contrast against the glass is comfortable (accents are also text and button fills)
    let mut accent = from_hsl(h, s.clamp(0.5, 0.9), 0.68);
    let mut l = 0.68;
    while contrast(accent, panel_solid_for(tint)) < 6.0 && l < 0.92 {
        l += 0.03;
        accent = from_hsl(h, s.clamp(0.5, 0.9), l);
    }
    Song { accent, tint, light }
}

pub fn panel_solid_for(tint: Color32) -> Color32 {
    Color32::from_rgb(tint.r().saturating_add(3), tint.g().saturating_add(3), tint.b().saturating_add(4))
}

/// Blend towards `to` (used to ease the theme when the song changes).
pub fn lerp_song(from: Song, to: Song, t: f32) -> Song {
    Song {
        accent: lerp_color(from.accent, to.accent, t),
        tint: lerp_color(from.tint, to.tint, t),
        light: from.light + (to.light - from.light) * t,
    }
}

/// The three colours of the recipe "duo". In a light theme `dark` is the lighter one.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Duo {
    pub dark: Color32,
    pub mid: Color32,
    pub light: Color32,
}

/// The colours for a cover, or `None` if it is grey.
pub fn duo_for(palette: [Color32; 3]) -> Option<Duo> {
    // A palette with fewer than three colours is filled up with the default ones.
    let is_filler = |color: &Color32| DEFAULT_PALETTE.contains(color);
    let (hue, saturation, lightness) = to_hsl(palette[0]);
    if is_filler(&palette[0]) || saturation < GREY {
        return None;
    }
    let distance = |other: f32| {
        let apart = (other - hue).abs();
        apart.min(1.0 - apart)
    };
    let other = palette
        .into_iter()
        .filter(|color| !is_filler(color))
        .map(to_hsl)
        .max_by(|a, b| (a.1 * distance(a.0)).total_cmp(&(b.1 * distance(b.0))));
    let (light_hue, light_saturation, mut light_lightness) = other.filter(|own| distance(own.0) > 0.0).unwrap_or((hue, saturation, lightness));

    let dark_lightness = (lightness * 0.25).clamp(0.08, 0.16);
    let dark = from_hsl(hue, saturation, dark_lightness);
    let mut light = from_hsl(light_hue, light_saturation, light_lightness);
    while contrast(light, dark) < 7.0 && light_lightness < 1.0 {
        light_lightness = (light_lightness + 0.01).min(1.0);
        light = from_hsl(light_hue, light_saturation, light_lightness);
    }
    Some(Duo { dark, mid: from_hsl(hue, saturation, f32::midpoint(dark_lightness, light_lightness)), light })
}

impl Duo {
    /// Three colours for the wallpaper.
    pub fn wallpaper(self) -> [Color32; 3] {
        [self.mid, lerp_color(self.mid, self.light, 0.35), lerp_color(self.mid, self.dark, 0.5)]
    }

    /// The colour closest to `color` on the line from `dark` to `light`, and as opaque.
    pub fn on_axis(self, color: Color32) -> Color32 {
        lerp_color(self.dark, self.light, self.share(solid(color))).gamma_multiply(f32::from(color.a()) / 255.0)
    }

    /// Where on that line it is: 0 at `dark`, 1 at `light`.
    fn share(self, color: Color32) -> f32 {
        let from_dark = |color: Color32| {
            let channel = |of: fn(&Color32) -> u8| f32::from(of(&color)) - f32::from(of(&self.dark));
            [channel(Color32::r), channel(Color32::g), channel(Color32::b)]
        };
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let line = from_dark(self.light);
        let length = dot(line, line);
        if length > 0.0 { (dot(from_dark(color), line) / length).clamp(0.0, 1.0) } else { 0.0 }
    }

    /// The same with a `light` that can be read on `dark`. A file can have two that are hardly different.
    pub fn apart(self) -> Self {
        Self { light: readable(self.light, self.dark), ..self }
    }

    /// What the flood makes of `color` on the other side of its front.
    fn swapped(self, color: Color32) -> Color32 {
        let swap = |of: fn(&Color32) -> u8| {
            (i16::from(of(&self.dark)) + i16::from(of(&self.light)) - i16::from(of(&color))).clamp(0, 255) as u8
        };
        Color32::from_rgb(swap(Color32::r), swap(Color32::g), swap(Color32::b))
    }

    /// Whether `text` can be read on `ground`, and still if the flood has swapped both.
    pub fn is_readable_on_both_sides(self, text: Color32, ground: Color32) -> bool {
        contrast(text, ground) >= READABLE && contrast(self.swapped(text), self.swapped(ground)) >= READABLE
    }

    /// The colours on the line, from the one at `share` outwards.
    fn outwards(self, share: f32) -> impl Iterator<Item = Color32> {
        (0..=100_u8)
            .map(|step| f32::from(step) / 100.0)
            .flat_map(move |step| [share + step, share - step])
            .map(move |share| lerp_color(self.dark, self.light, share.clamp(0.0, 1.0)))
    }

    /// The colour closest to `text` on the line that can be read on all `grounds` on both sides.
    pub fn readable_on_both_sides(self, text: Color32, grounds: &[Color32]) -> Option<Color32> {
        let own = self.share(grounds.first().map_or(text, |ground| ground.blend(text)));
        self.outwards(own).find(|text| grounds.iter().all(|ground| self.is_readable_on_both_sides(*text, *ground)))
    }

    /// The ground closest to `color` on the line that `dark` or `light` can be read on, on both sides.
    /// It keeps a ground that it gave before, so that what is painted and what text is chosen for are the same.
    pub fn ground(self, color: Color32) -> Color32 {
        let nearest = self.on_axis(color);
        let is_rounded = nearest.to_array().iter().zip(color.to_array()).all(|(a, b)| a.abs_diff(b) <= 1);
        let own = if is_rounded { color } else { nearest };
        let carries_text = |ground: &Color32| [self.dark, self.light].iter().any(|text| self.is_readable_on_both_sides(*text, *ground));
        std::iter::once(own).chain(self.outwards(self.share(own))).find(carries_text).unwrap_or(self.dark)
    }
}

/// `text` for the ground `dark` of a flood, where it can also be read once the front has gone over it.
/// If the two are too close for that, it is `light`; [`Duo::apart`] keeps them from being so.
#[cfg_attr(not(test), expect(dead_code, reason = "Flood's pages will be drawn with it"))]
pub fn readable_on_both(text: Color32, duo: Duo) -> Color32 {
    duo.readable_on_both_sides(text, &[duo.dark]).unwrap_or(duo.light)
}

/// The colours of the cover if it has any, as light or dark a theme as the file's `fixed` ones.
pub fn duo_like(fixed: Duo, cover: Option<[Color32; 3]>) -> Duo {
    let Some(own) = cover.and_then(duo_for) else { return fixed };
    if luminance(fixed.dark) > luminance(fixed.light) {
        Duo { dark: own.light, light: own.dark, ..own }
    } else {
        own
    }
}

pub fn lerp_duo(from: Duo, to: Duo, t: f32) -> Duo {
    Duo {
        dark: lerp_color(from.dark, to.dark, t),
        mid: lerp_color(from.mid, to.mid, t),
        light: lerp_color(from.light, to.light, t),
    }
}

/// The contrast text needs.
pub const READABLE: f32 = 4.5;

/// `text`, moved as little as possible towards black or white until it can be read on `ground`.
pub fn readable(text: Color32, ground: Color32) -> Color32 {
    readable_on(text, &[ground]).unwrap_or(text)
}

/// The same for several grounds at once, if there is such a colour.
pub fn readable_on(text: Color32, grounds: &[Color32]) -> Option<Color32> {
    let can_be_read = |text: Color32| grounds.iter().all(|ground| contrast(text, *ground) >= READABLE);
    if can_be_read(text) {
        return Some(text);
    }
    let moved = [Color32::BLACK, Color32::WHITE].into_iter().filter(|end| can_be_read(*end)).map(|end| {
        let (mut too_near, mut far_enough) = (0.0, 1.0);
        for _ in 0..8 {
            let between = f32::midpoint(too_near, far_enough);
            if can_be_read(lerp_color(text, end, between)) {
                far_enough = between;
            } else {
                too_near = between;
            }
        }
        lerp_color(text, end, far_enough)
    });
    moved.min_by(|a, b| color_dist(text, *a).total_cmp(&color_dist(text, *b)))
}

/// Wallpaper colours used while nothing is playing.
pub const DEFAULT_PALETTE: [Color32; 3] = [
    Color32::from_rgb(86, 150, 104),
    Color32::from_rgb(72, 130, 156),
    Color32::from_rgb(110, 96, 168),
];

pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

// ------------------------------------------------------------- song colours

/// The colours of a cover that the window needs.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct CoverColors {
    pub palette: [Color32; 3],
    pub ends: Ends,
}

/// The cover is looked at in this many spots along each edge. They are about as large as a letter in
/// front of its reflection, and the reflection is never blurred further than to the next one.
const SPOTS: usize = 32;
const DEPTHS: usize = (MIRROR_DEPTH * SPOTS as f32) as usize + 1;

/// Two colours for each depth of the reflection, as opaque as it is there. Every channel of every spot
/// in that depth lies between them, so its lightness does too, whatever the reflection lies on.
pub type Ends = [[Color32; 2]; DEPTHS];

/// The reflection of a cover that has nothing darker or lighter than these two.
pub fn ends_between(colors: [Color32; 2]) -> Ends {
    std::array::from_fn(|depth| colors.map(|color| color.gamma_multiply(mirror_fade(depth as f32 / SPOTS as f32))))
}

/// That of a cover nobody has looked at.
pub fn any_cover() -> Ends {
    ends_between([Color32::BLACK, Color32::WHITE])
}

impl CoverColors {
    pub fn from_rgba(rgba: &[u8], width: usize, height: usize) -> Self {
        Self { palette: palette_from_rgba(rgba, width, height), ends: ends_from_rgba(rgba, width, height) }
    }
}

/// How much is left of the reflection `far` below the cover, as in `cover3d`'s shaders.
pub(super) fn mirror_fade(far: f32) -> f32 {
    let t = (far / MIRROR_DEPTH).clamp(0.0, 1.0);
    (1.0 - t * t * (3.0 - 2.0 * t)).powf(MIRROR_CURVE)
}

/// The tone the shaders give a colour `far` below the cover.
fn mirror_tone(color: Color32, far: f32) -> Color32 {
    let [r, g, b] = [color.r(), color.g(), color.b()].map(|v| f32::from(v) / 255.0);
    let grey = 0.3 * r + 0.6 * g + 0.1 * b;
    let toned = |v: f32, tint: f32| (((v * 0.75 + grey * 0.25) * 0.95 + tint * (1.0 - far)).min(1.0) * 255.0).round() as u8;
    Color32::from_rgb(toned(r, 0.02), toned(g, 0.025), toned(b, 0.04))
}

fn ends_from_rgba(rgba: &[u8], width: usize, height: usize) -> Ends {
    if width == 0 || height == 0 || rgba.len() < width * height * 4 {
        return any_cover();
    }
    let pixels = |at: usize, length: usize| {
        let from = at * length / SPOTS;
        from..((at + 1) * length / SPOTS).max(from + 1)
    };
    let spot = |x: usize, depth: usize| {
        let (mut sum, mut count) = ([0_u32; 3], 0);
        for y in pixels(SPOTS - 1 - depth, height) {
            for x in pixels(x, width) {
                let at = (y * width + x) * 4;
                (0..3).for_each(|channel| sum[channel] += u32::from(rgba[at + channel]));
                count += 1;
            }
        }
        let [r, g, b] = sum.map(|sum| (sum / count) as u8);
        Color32::from_rgb(r, g, b)
    };
    let between = |[dark, light]: [Color32; 2], [darker, lighter]: [Color32; 2]| [each_channel(dark, darker, u8::min), each_channel(light, lighter, u8::max)];
    let nothing = [Color32::WHITE, Color32::BLACK];
    let rows: [_; DEPTHS + 1] = std::array::from_fn(|depth| (0..SPOTS).map(|x| [spot(x, depth); 2]).fold(nothing, between));
    std::array::from_fn(|depth| {
        let far = depth as f32 / SPOTS as f32;
        let blurred = rows[depth.saturating_sub(1)..=depth + 1].iter().copied().fold(nothing, between);
        blurred.map(|color| mirror_tone(color, far).gamma_multiply(mirror_fade(far)))
    })
}

/// Pick up to three vivid colours from cover art (RGBA8).
pub fn palette_from_rgba(rgba: &[u8], width: usize, height: usize) -> [Color32; 3] {
    let total = width * height;
    if total == 0 || rgba.len() < total * 4 {
        return DEFAULT_PALETTE;
    }
    let step = (total / 2048).max(1);
    let mut buckets: std::collections::HashMap<(u8, u8, u8), (f32, u32)> =
        std::collections::HashMap::new();
    for i in (0..total).step_by(step) {
        let p = i * 4;
        if rgba[p + 3] < 160 {
            continue;
        }
        let (r, g, b) = (rgba[p], rgba[p + 1], rgba[p + 2]);
        let (rf, gf, bf) = (f32::from(r), f32::from(g), f32::from(b));
        let mx = rf.max(gf).max(bf);
        let mn = rf.min(gf).min(bf);
        let sat = if mx <= 0.0 { 0.0 } else { (mx - mn) / mx };
        if sat < 0.16 || mx < 36.0 || mn > 238.0 {
            continue; // grey, near-black or blown out
        }
        let key = (r >> 5, g >> 5, b >> 5);
        let entry = buckets.entry(key).or_insert((0.0, 0));
        entry.0 += sat;
        entry.1 += 1;
    }
    let mut ranked: Vec<((u8, u8, u8), f32)> = buckets
        .into_iter()
        .map(|(k, (w, n))| (k, w * (n as f32).sqrt()))
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));

    let mut picked: Vec<Color32> = Vec::new();
    for ((r, g, b), _) in ranked {
        if picked.len() >= 3 {
            break;
        }
        let c = vivid(Color32::from_rgb((r << 5) | 16, (g << 5) | 16, (b << 5) | 16));
        if picked.iter().any(|p| color_dist(*p, c) < 64.0) {
            continue;
        }
        picked.push(c);
    }
    for c in DEFAULT_PALETTE {
        if picked.len() >= 3 {
            break;
        }
        picked.push(c);
    }
    [picked[0], picked[1], picked[2]]
}

/// Lift a colour to a background-friendly vividness.
fn vivid(c: Color32) -> Color32 {
    let (r, g, b) = (f32::from(c.r()), f32::from(c.g()), f32::from(c.b()));
    let mean = (r + g + b) / 3.0;
    // more saturation …
    let mut out = [
        mean + (r - mean) * 1.35,
        mean + (g - mean) * 1.35,
        mean + (b - mean) * 1.35,
    ];
    // … normalised so the brightest channel sits around 185
    let mx = out.iter().copied().fold(0.0_f32, f32::max);
    if mx > 1.0 {
        let k = 185.0 / mx;
        let mn = out.iter().copied().fold(255.0_f32, f32::min);
        // do not push anything to black: keep a floor
        let floor = 18.0 - mn * k;
        for v in &mut out {
            *v = (*v * k).max(floor).clamp(0.0, 255.0);
        }
    }
    Color32::from_rgb(out[0] as u8, out[1] as u8, out[2] as u8)
}

fn color_dist(a: Color32, b: Color32) -> f32 {
    let d = |x: u8, y: u8| (f32::from(x) - f32::from(y)).powi(2);
    (d(a.r(), b.r()) + d(a.g(), b.g()) + d(a.b(), b.b())).sqrt()
}

/// `color` at `alpha` of 255. egui mixes in linear light here, which Glass is made for. Over a light
/// ground that is lighter than both colours, so a duo gets the plain share.
pub fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    if super::look().duo.is_some() {
        return color.gamma_multiply_u8(alpha);
    }
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

fn solid(color: Color32) -> Color32 {
    let full = |channel: u8| (u32::from(channel) * 255 / u32::from(color.a()).max(1)).min(255) as u8;
    Color32::from_rgb(full(color.r()), full(color.g()), full(color.b()))
}

/// `color` more and more opaque than `opacity`, up to fully.
pub fn denser(color: Color32, opacity: f32) -> impl Iterator<Item = Color32> {
    let solid = solid(color);
    (1..=20_u8).map(move |step| solid.gamma_multiply(opacity + (1.0 - opacity) * f32::from(step) / 20.0))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::theme::{look, Look};

    #[test]
    fn a_light_tint_gives_a_light_panel() {
        assert_eq!(panel_solid_for(Color32::WHITE), Color32::WHITE);
    }

    fn flat(c: Color32) -> [Color32; 3] {
        [c, c, c]
    }

    #[test]
    fn a_colourful_cover_gives_a_readable_accent_of_the_same_hue() {
        let blue = Color32::from_rgb(70, 110, 220);
        let t = theme_for([blue, Color32::from_rgb(90, 60, 160), Color32::from_rgb(30, 80, 120)]);
        assert!(contrast(t.accent, panel_solid_for(t.tint)) >= 6.0);
        assert!((to_hsl(t.accent).0 - to_hsl(blue).0).abs() < 0.05, "same hue");
        assert!(luminance(t.tint) < 0.02, "the glass stays dark");
    }

    #[test]
    fn every_hue_stays_readable_on_the_glass_and_under_dark_button_text() {
        for step in 0..72 {
            let c = from_hsl(step as f32 / 72.0, 0.85, 0.5);
            let t = theme_for(flat(c));
            assert!(contrast(t.accent, panel_solid_for(t.tint)) >= 4.5, "hue {step}: {:?}", t.accent);
            assert!(contrast(t.accent, look().on_accent) >= 5.0, "hue {step}: dark text on the accent");
        }
    }

    #[test]
    fn grey_black_and_white_covers_fall_back_to_the_default_accent() {
        for c in [Color32::from_gray(128), Color32::from_gray(8), Color32::from_gray(250), Color32::from_rgb(120, 124, 122)] {
            assert_eq!(theme_for(flat(c)).accent, DEFAULT_ACCENT, "{c:?}");
        }
    }

    #[test]
    fn bright_covers_get_more_opaque_panels_than_dark_ones() {
        let dark = theme_for(flat(Color32::from_rgb(30, 20, 90)));
        let bright = theme_for(flat(Color32::from_rgb(255, 235, 120)));
        assert!(bright.light > 0.8 && dark.light < 0.2, "{} {}", bright.light, dark.light);
        let a_dark = Look::glass(dark).panel.a();
        let a_bright = Look::glass(bright).panel.a();
        assert!(a_bright > a_dark + 30, "{a_bright} vs {a_dark}");
    }

    /// Always the same colours, for any `seed` but zero.
    pub fn colours(mut seed: u64) -> impl FnMut() -> Color32 {
        move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let [r, g, b, ..] = seed.to_be_bytes();
            Color32::from_rgb(r, g, b)
        }
    }

    #[test]
    fn light_can_be_read_on_dark() {
        let mut next = colours(7);
        let palettes: Vec<_> = (0..2000).map(|_| [next(), next(), next()]).collect();
        let duos: Vec<_> = palettes.iter().filter_map(|palette| Some((palette, duo_for(*palette)?))).collect();
        assert!(duos.len() > 1500, "only {} are not grey", duos.len());
        for (palette, duo) in duos {
            assert!(contrast(duo.light, duo.dark) >= 7.0, "{palette:?} {duo:?}");
            let [dark, mid, light] = [duo.dark, duo.mid, duo.light].map(|c| to_hsl(c).2);
            assert!((0.075..=0.165).contains(&dark), "{palette:?} {duo:?}");
            assert!((mid - (dark + light) / 2.0).abs() < 0.01, "{palette:?} {duo:?}");
        }
    }

    /// How far `color` is beside the line from `dark` to `light`, in the channel where it is furthest.
    pub fn beside(duo: Duo, color: Color32) -> f32 {
        let channels = |color: Color32| [color.r(), color.g(), color.b()].map(f32::from);
        let [dark, light, color] = [duo.dark, duo.light, color].map(channels);
        let off = |t: f32| (0..3).map(|i| (dark[i] + (light[i] - dark[i]) * t - color[i]).abs()).fold(0.0, f32::max);
        (0..=1000_u16).map(|step| off(f32::from(step) / 1000.0)).fold(f32::INFINITY, f32::min)
    }

    /// What the flood makes of `color` on the other side of its front.
    pub fn swapped(duo: Duo, color: Color32) -> Color32 {
        let [dark, light, color] = [duo.dark, duo.light, color].map(|color| color.to_array().map(i16::from));
        let [r, g, b] = [0, 1, 2].map(|i| (dark[i] + light[i] - color[i]).clamp(0, 255) as u8);
        Color32::from_rgb(r, g, b)
    }

    /// 500 of any colours, among them some that are hardly apart, and as many from covers, on the way
    /// from one song to the next, and halfway there.
    pub fn duos() -> Vec<Duo> {
        let mut next = colours(11);
        let any: Vec<Duo> = (0..500).map(|_| Duo { dark: next(), mid: next(), light: next() }).collect();
        let covers: Vec<Duo> = (0..800).filter_map(|_| duo_for([next(), next(), next()])).take(500).collect();
        assert_eq!(covers.len(), 500);
        let greys = [(0, 0), (118, 125), (125, 118), (255, 254)].map(|(dark, light)| Duo { dark: Color32::from_gray(dark), mid: Color32::from_gray(120), light: Color32::from_gray(light) });
        let glides: Vec<Duo> = covers.windows(2).zip(&any).map(|(two, by)| lerp_duo(two[0], Duo { dark: two[1].light, light: two[1].dark, ..two[1] }, f32::from(by.dark.r()) / 255.0)).collect();
        let halfway = covers.windows(2).map(|two| lerp_duo(two[0], two[1], 0.5)).collect();
        [any, covers, glides, halfway, greys.to_vec()].concat()
    }

    #[test]
    fn text_can_be_read_on_both_sides_of_the_front() {
        let mut next = colours(12);
        for own in duos() {
            let duo = own.apart();
            assert_eq!(duo.dark, own.dark);
            if contrast(own.light, own.dark) >= READABLE {
                assert_eq!(duo, own);
            }
            for opacity in [0.2, 0.4, 0.6, 0.8, 1.0] {
                for text in [duo.light, duo.mid, duo.dark, next()] {
                    let seen = readable_on_both(text.gamma_multiply(opacity), duo);
                    let both = [contrast(seen, duo.dark), contrast(swapped(duo, seen), duo.light)];
                    assert!(both.iter().all(|contrast| *contrast >= READABLE), "{both:?} for {text:?} at {opacity} in {duo:?}");
                    assert!(beside(duo, seen) <= 1.0, "{seen:?} in {duo:?}");
                }
            }
            assert_eq!(readable_on_both(duo.light, duo), duo.light);
        }
    }

    #[test]
    fn a_colour_is_moved_to_the_line_and_stays_as_opaque() {
        let duo = Duo { dark: Color32::from_rgb(0x1b, 0x10, 0x30), mid: Color32::from_rgb(0x5b, 0x3f, 0x9e), light: Color32::from_rgb(0xd9, 0xc8, 0xff) };
        assert_eq!([duo.on_axis(duo.dark), duo.on_axis(duo.light)], [duo.dark, duo.light]);
        assert_eq!([Color32::BLACK, Color32::WHITE].map(|color| duo.on_axis(color)), [duo.dark, duo.light]);
        assert_eq!(duo.on_axis(Color32::TRANSPARENT), Color32::TRANSPARENT);
        assert!(beside(duo, Color32::RED) > 50.0 && beside(duo, duo.on_axis(Color32::RED)) <= 1.0);
        for color in [duo.light, Color32::RED] {
            for step in 1..=20_u8 {
                let thin = color.gamma_multiply(f32::from(step) / 20.0);
                assert_eq!(duo.on_axis(thin).a(), thin.a());
            }
        }
        for step in 1..=50_u8 {
            let thin = duo.light.gamma_multiply(f32::from(step) / 50.0);
            let [before, after] = [thin, duo.on_axis(thin)].map(|color| duo.dark.blend(color));
            assert!(color_dist(before, after) < 3.0, "{thin:?}: {before:?} became {after:?}");
        }
        let nothing = Duo { light: duo.dark, ..duo };
        assert_eq!(nothing.on_axis(Color32::RED), duo.dark);
    }

    #[test]
    fn a_duo_has_the_hues_of_the_cover() {
        let hue = |c| to_hsl(c).0;
        let near = |a: f32, b: f32| { let d = (a - b).abs(); d.min(1.0 - d) < 0.02 };
        let [blue, violet, orange] = [(60, 90, 185), (100, 80, 185), (185, 120, 40)].map(|(r, g, b)| Color32::from_rgb(r, g, b));
        let duo = duo_for([blue, violet, orange]).unwrap();
        assert!(near(hue(duo.dark), hue(blue)) && near(hue(duo.mid), hue(blue)) && near(hue(duo.light), hue(orange)), "{duo:?}");
        assert!((to_hsl(duo.mid).1 - to_hsl(blue).1).abs() < 0.02, "the main colour's saturation");

        // The palette of a cover with one colour is filled up with colours that are not in it.
        let duo = duo_for([orange, DEFAULT_PALETTE[0], DEFAULT_PALETTE[1]]).unwrap();
        assert!(near(hue(duo.light), hue(orange)), "{duo:?}");
    }

    #[test]
    fn a_grey_cover_has_no_duo() {
        let grey: Vec<u8> = (0..64 * 64_u32).flat_map(|i| [(i % 200) as u8, (i % 200) as u8, (i % 200) as u8, 255]).collect();
        assert_eq!(duo_for(palette_from_rgba(&grey, 64, 64)), None);
        assert_eq!(duo_for(flat(Color32::from_rgb(120, 124, 122))), None);
    }

    #[test]
    fn the_ends_lie_around_the_spots_of_each_depth() {
        let mut cover = [70, 90, 110, 255].repeat(320 * 320);
        let mut paint = |x: usize, y: usize, size: usize, color: [u8; 4]| {
            for at in (0..size * size).map(|i| ((y + i / size) * 320 + x + i % size) * 4) {
                cover[at..at + 4].copy_from_slice(&color);
            }
        };
        paint(5, 315, 1, [255; 4]);
        paint(100, 20, 100, [255; 4]);
        paint(200, 280, 40, [220, 180, 90, 255]);
        paint(40, 280, 40, [4, 2, 1, 255]);
        let colors = CoverColors::from_rgba(&cover, 320, 320);
        let seen = |depth: usize, colors: [(u8, u8, u8); 2]| {
            let far = depth as f32 / 32.0;
            colors.map(|(r, g, b)| mirror_tone(Color32::from_rgb(r, g, b), far).gamma_multiply(mirror_fade(far)))
        };
        // The one white pixel is only a hundredth of its spot; the highest blue is that of the ground.
        assert_eq!(colors.ends[0], seen(0, [(4, 2, 1), (220, 180, 111)]));
        assert_eq!(colors.ends[8], seen(8, [(70, 90, 110); 2]), "above the squares");
        assert_eq!(colors.palette, palette_from_rgba(&cover, 320, 320));
        assert_eq!(CoverColors::from_rgba(&cover[..40], 320, 320).ends, any_cover());
        assert_eq!(CoverColors::from_rgba(&[200, 200, 200, 255], 1, 1).ends[3], seen(3, [(200, 200, 200); 2]));
    }

    #[test]
    fn unreadable_text_is_moved_until_it_can_be_read() {
        let mut next = colours(11);
        for _ in 0..2000 {
            let (text, ground) = (next(), next());
            let moved = readable(text, ground);
            assert!(contrast(moved, ground) >= READABLE, "{text:?} on {ground:?} became {moved:?}");
            if contrast(text, ground) >= READABLE {
                assert_eq!(moved, text);
            } else {
                assert!(contrast(moved, ground) < READABLE + 0.5, "{text:?} on {ground:?} went too far: {moved:?}");
            }
        }
    }

    #[test]
    fn text_goes_where_the_step_is_smaller() {
        let yellow = Color32::from_rgb(249, 226, 175);
        assert!(luminance(readable(yellow, Color32::from_rgb(244, 239, 230))) < luminance(yellow));
        assert!(luminance(readable(Color32::from_gray(60), Color32::from_gray(20))) > luminance(Color32::from_gray(60)));
        let grey = Color32::from_gray(118);
        assert!(luminance(readable(Color32::from_gray(130), grey)) > luminance(grey));
        assert!(luminance(readable(Color32::from_gray(100), grey)) < luminance(grey));
    }

    #[test]
    fn no_text_can_be_read_on_black_and_white() {
        let grey = Color32::from_gray(70);
        assert_eq!(readable_on(grey, &[Color32::BLACK, Color32::WHITE]), None);
        let moved = readable_on(grey, &[Color32::BLACK, Color32::from_gray(60)]).unwrap();
        assert!(contrast(moved, Color32::BLACK) >= READABLE && contrast(moved, Color32::from_gray(60)) >= READABLE);
    }

    #[test]
    fn the_theme_glides_between_two_songs() {
        let a = Song::default();
        let b = theme_for(flat(Color32::from_rgb(220, 60, 90)));
        assert_eq!(lerp_song(a, b, 0.0), a);
        assert_eq!(lerp_song(a, b, 1.0), b);
        let mid = lerp_song(a, b, 0.5);
        assert!(mid != a && mid != b);
    }
}
