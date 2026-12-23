use eframe::egui::Color32;

use super::Song;

pub const DEFAULT_ACCENT: Color32 = Color32::from_rgb(166, 227, 161); // green
pub(super) const DEFAULT_TINT: Color32 = Color32::from_rgb(17, 18, 28);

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
    let lin = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// WCAG contrast ratio of two colours.
pub fn contrast(a: Color32, b: Color32) -> f32 {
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
    if s < 0.22 {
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

/// Wallpaper colours used while nothing is playing.
pub const DEFAULT_PALETTE: [Color32; 3] = [
    Color32::from_rgb(86, 150, 104),
    Color32::from_rgb(72, 130, 156),
    Color32::from_rgb(110, 96, 168),
];

/// A translucent "acrylic" frame: dark glass with a hairline edge.
pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

// ------------------------------------------------------------- song colours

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

pub fn with_alpha(color: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)
}

#[cfg(test)]
mod tests {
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
