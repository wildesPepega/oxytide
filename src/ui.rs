//! Theme and small custom widgets shared by all views.

use std::cell::Cell;
use std::time::Duration;

use eframe::egui::{
    self, Rect, Align2, Color32, FontFamily, FontId, Response, RichText, Sense, Stroke, TextStyle, Ui,
};
pub use egui_phosphor::regular as icons;

use crate::flood::Hole;
use crate::theme::color::{from_hsl, lerp_color, luminance, to_hsl, with_alpha, DEFAULT_PALETTE};
use crate::theme::{file_look, look, popup_look, Look};

thread_local! {
    /// The three colours of the song's wallpaper (as they glide from song to song).
    static WALL: Cell<[Color32; 3]> = const { Cell::new(DEFAULT_PALETTE) };
}

/// Tell the widgets the wallpaper's current colours (every frame, they glide).
pub fn set_wall_colors(colors: &[Color32; 3]) {
    WALL.set(*colors);
}

/// The colours of the "Liked songs" tile: the wallpaper's three colours, made bright and clear
/// enough for a dark heart on top. They follow the song like the rest of the theme.
pub fn liked_colors() -> [Color32; 3] {
    let bright = |c: Color32| {
        let (h, s, _) = to_hsl(c);
        from_hsl(h, (s * 0.9).clamp(0.45, 0.85), 0.72)
    };
    WALL.get().map(bright)
}

/// The dark field behind plots and meters: the glass, a little darker.
pub fn plot_background() -> Color32 {
    lerp_color(look().background, look().panel_solid, 0.5)
}

/// Eases a value from wherever it is to a new goal over a set time (smoothstep), and starts over
/// from the current value whenever the goal changes: colours that glide instead of jump.
pub struct Glide<T> {
    from: T,
    goal: T,
    t0: f64,
    secs: f32,
    /// It jumps to the next goal it is asked for.
    is_settled: bool,
}

impl<T: Copy + PartialEq> Glide<T> {
    pub fn new(value: T) -> Self {
        Self { from: value, goal: value, t0: 0.0, secs: 1.0, is_settled: false }
    }

    /// The window is gone, and the clock of the next one starts at 0.
    pub fn settle(&mut self) {
        *self = Self { is_settled: true, ..Self::new(self.goal) };
    }

    fn progress(&self, now: f64) -> f32 {
        let t = (((now - self.t0) as f32) / self.secs.max(0.01)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// The value at `now`. A new `goal` starts a glide of `secs`, `head_start` seconds
    /// of which have already passed (the song changed a moment ago).
    pub fn at(&mut self, now: f64, goal: T, secs: f32, head_start: f32, lerp: impl Fn(T, T, f32) -> T) -> T {
        if std::mem::take(&mut self.is_settled) {
            *self = Self::new(goal);
        }
        if goal != self.goal {
            self.from = lerp(self.from, self.goal, self.progress(now));
            self.goal = goal;
            self.secs = secs.max(0.2);
            self.t0 = now - f64::from(head_start).clamp(0.0, f64::from(self.secs) * 0.6);
        }
        lerp(self.from, self.goal, self.progress(now))
    }

    pub fn done(&self, now: f64) -> bool {
        (now - self.t0) as f32 >= self.secs
    }

    pub fn secs(&self) -> f32 {
        self.secs
    }
}

/// Box-filter RGBA8 down to a tiny square; stretched back up it reads as a blur.
pub fn blur_thumb(rgba: &[u8], width: usize, height: usize) -> egui::ColorImage {
    // average down to a small image, then blur that: stretched with linear
    // filtering this gives a soft, artefact-free backdrop
    let n = 32;
    if width == 0 || height == 0 || rgba.len() < width * height * 4 {
        return egui::ColorImage::new([n, n], look().background);
    }
    let mut px = vec![[0f32; 3]; n * n];
    for cy in 0..n {
        for cx in 0..n {
            let x0 = cx * width / n;
            let x1 = (((cx + 1) * width / n).max(x0 + 1)).min(width);
            let y0 = cy * height / n;
            let y1 = (((cy + 1) * height / n).max(y0 + 1)).min(height);
            let mut sum = [0f32; 3];
            let mut cnt = 0f32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = (y * width + x) * 4;
                    for c in 0..3 {
                        sum[c] += f32::from(rgba[p + c]);
                    }
                    cnt += 1.0;
                }
            }
            px[cy * n + cx] = sum.map(|v| v / cnt.max(1.0));
        }
    }
    // three box-blur passes ≈ a gaussian, edges clamped
    let radius = 3isize;
    for _ in 0..3 {
        for horizontal in [true, false] {
            let src = px.clone();
            for y in 0..n {
                for x in 0..n {
                    let mut sum = [0f32; 3];
                    for d in -radius..=radius {
                        let (sx, sy) = if horizontal {
                            ((x as isize + d).clamp(0, n as isize - 1) as usize, y)
                        } else {
                            (x, (y as isize + d).clamp(0, n as isize - 1) as usize)
                        };
                        let v = src[sy * n + sx];
                        for c in 0..3 {
                            sum[c] += v[c];
                        }
                    }
                    px[y * n + x] = sum.map(|v| v / (2 * radius + 1) as f32);
                }
            }
        }
    }
    // a little extra saturation: blurring washes colours out
    let mut img = egui::ColorImage::new([n, n], look().background);
    for (out, v) in img.pixels.iter_mut().zip(px) {
        let grey = (v[0] + v[1] + v[2]) / 3.0;
        let c = v.map(|x| (grey + (x - grey) * 1.35).clamp(0.0, 255.0) as u8);
        *out = Color32::from_rgb(c[0], c[1], c[2]);
    }
    img
}

/// The full-window wallpaper: the current cover, heavily blurred, filling
/// the window and dimmed so text stays readable. `previous` fades out while
/// `cover` fades in (`t` 0‥1). Without a cover the palette glows instead.
/// How the wallpaper moves.
#[derive(Clone, Copy, Default)]
pub struct WallFx {
    /// Drifting colour fields instead of the blurred cover.
    pub fluid: bool,
    pub time: f32,
}

/// A soft round glow: opaque in the middle, nothing at the edge.
pub fn soft_orb(painter: &egui::Painter, center: egui::Pos2, radius: f32, color: Color32) {
    soft_ellipse(painter, center, egui::vec2(radius, radius), color);
}

/// A soft elliptical glow with a smooth, bell-shaped falloff (rings of vertices, so it never looks like a cone).
pub fn soft_ellipse(painter: &egui::Painter, center: egui::Pos2, radii: egui::Vec2, color: Color32) {
    const SEGMENTS: usize = 40;
    // (distance from the middle, strength): close to a Gaussian
    const RINGS: [(f32, f32); 6] = [(0.0, 1.0), (0.25, 0.80), (0.5, 0.42), (0.72, 0.16), (0.88, 0.04), (1.0, 0.0)];
    let mut mesh = egui::Mesh::default();
    let is_duo = look().duo.is_some();
    let at = |k: f32| {
        if is_duo {
            return color.gamma_multiply(k);
        }
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), (f32::from(color.a()) * k) as u8)
    };
    mesh.colored_vertex(center, at(1.0));
    for &(r, k) in RINGS.iter().skip(1) {
        for i in 0..SEGMENTS {
            let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
            mesh.colored_vertex(center + egui::vec2(a.cos() * radii.x * r, a.sin() * radii.y * r), at(k));
        }
    }
    let n = SEGMENTS as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    for ring in 0..(RINGS.len() as u32 - 2) {
        let base = 1 + ring * n;
        for i in 0..n {
            let (a, b) = (base + i, base + (i + 1) % n);
            let (c, d) = (a + n, b + n);
            mesh.add_triangle(a, b, d);
            mesh.add_triangle(a, d, c);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Big colour fields in the song's colours that drift slowly.
fn paint_fluid(painter: &egui::Painter, rect: Rect, colors: &[Color32; 3], fx: WallFx) {
    let fields = [
        colors[0],
        colors[1],
        colors[2],
        lerp_color(colors[0], colors[2], 0.5),
        lerp_color(colors[1], Color32::WHITE, 0.25),
    ];
    let size = rect.width().max(rect.height());
    for (i, color) in fields.iter().enumerate() {
        let k = i as f32;
        let x = 0.5 + 0.42 * (fx.time * (0.07 + 0.021 * k) + k * 2.1).sin();
        let y = 0.5 + 0.40 * (fx.time * (0.06 + 0.017 * k) + k * 1.3).cos();
        let center = egui::pos2(rect.left() + rect.width() * x, rect.top() + rect.height() * y);
        let radius = size * (0.46 + 0.04 * (fx.time * 0.15 + k).sin()) * 1.0;
        soft_orb(painter, center, radius, with_alpha(*color, 120));
    }
}

pub fn paint_song_wallpaper(
    ctx: &egui::Context,
    colors: &[Color32; 3],
    cover: Option<egui::TextureId>,
    previous: Option<egui::TextureId>,
    t: f32,
    fx: WallFx,
) {
    let rect = ctx.screen_rect();
    let painter = ctx.layer_painter(egui::LayerId::background());
    let l = file_look();
    painter.rect_filled(rect, 0.0, l.background);

    // a square cover filling a wide window: crop top and bottom
    let aspect = rect.height() / rect.width().max(1.0);
    let uv = if aspect < 1.0 {
        Rect::from_min_max(egui::pos2(0.0, 0.5 - aspect * 0.5), egui::pos2(1.0, 0.5 + aspect * 0.5))
    } else {
        let w = 1.0 / aspect;
        Rect::from_min_max(egui::pos2(0.5 - w * 0.5, 0.0), egui::pos2(0.5 + w * 0.5, 1.0))
    };
    let alpha = |a: f32| {
        let v = (a.clamp(0.0, 1.0) * 255.0) as u8;
        Color32::from_rgba_premultiplied(v, v, v, v)
    };
    match (cover, previous) {
        _ if fx.fluid => paint_fluid(&painter, rect, colors, fx),
        (Some(new), old) => {
            if let Some(old) = old.filter(|_| t < 1.0) {
                painter.image(old, rect, uv, Color32::WHITE);
            }
            painter.image(new, rect, uv, alpha(t));
        }
        (None, _) => paint_palette_glow(&painter, rect, colors),
    }

    if l.duo.is_some() {
        painter.rect_filled(rect, 0.0, crate::theme::veil());
        return;
    }
    // dim evenly, a little more towards the edges and the bottom
    painter.rect_filled(rect, 0.0, crate::theme::glass_veil());
    let mut shade = egui::Mesh::default();
    let mid = rect.top() + rect.height() * 0.45;
    shade.colored_vertex(egui::pos2(rect.left(), mid), Color32::TRANSPARENT);
    shade.colored_vertex(egui::pos2(rect.right(), mid), Color32::TRANSPARENT);
    shade.colored_vertex(egui::pos2(rect.right(), rect.bottom()), Color32::from_black_alpha(70));
    shade.colored_vertex(egui::pos2(rect.left(), rect.bottom()), Color32::from_black_alpha(70));
    shade.add_triangle(0, 1, 2);
    shade.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(shade));
}

/// Soft colour glows, used while no cover is available.
fn paint_palette_glow(painter: &egui::Painter, rect: Rect, colors: &[Color32; 3]) {
    let blobs = [
        (egui::pos2(0.16, 0.10), 1.00_f32),
        (egui::pos2(0.90, 0.25), 0.90),
        (egui::pos2(0.50, 0.95), 1.05),
    ];
    let (nx, ny) = (28, 16);
    let aspect = rect.width() / rect.height().max(1.0);
    let mut mesh = egui::Mesh::default();
    for j in 0..=ny {
        for i in 0..=nx {
            let u = i as f32 / nx as f32;
            let v = j as f32 / ny as f32;
            let (mut r, mut g, mut b, mut a) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
            for (k, (centre, radius)) in blobs.iter().enumerate() {
                let dx = (u - centre.x) * aspect;
                let dy = v - centre.y;
                let d = (dx * dx + dy * dy).sqrt() / radius;
                let w = (1.0 - d).clamp(0.0, 1.0).powi(2);
                let c = colors[k];
                r += f32::from(c.r()) * w;
                g += f32::from(c.g()) * w;
                b += f32::from(c.b()) * w;
                a += w;
            }
            let color = Color32::from_rgba_unmultiplied(
                (r / a.max(0.001)) as u8,
                (g / a.max(0.001)) as u8,
                (b / a.max(0.001)) as u8,
                (a.clamp(0.0, 1.0) * 140.0) as u8,
            );
            mesh.colored_vertex(egui::pos2(rect.left() + u * rect.width(), rect.top() + v * rect.height()), color);
        }
    }
    let stride = nx + 1;
    for j in 0..ny {
        for i in 0..nx {
            let idx = (j * stride + i) as u32;
            mesh.add_triangle(idx, idx + 1, idx + stride as u32 + 1);
            mesh.add_triangle(idx, idx + stride as u32 + 1, idx + stride as u32);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Family with the filled Phosphor glyphs (play, heart, …).
pub fn fill_family() -> FontFamily {
    FontFamily::Name("phosphor-fill".into())
}

/// Family with the bold Phosphor glyphs.
pub fn bold_family() -> FontFamily {
    FontFamily::Name("phosphor-bold".into())
}

/// Bold text: the family of the role "strong", with egui's emphasis colour.
pub fn strong(text: RichText) -> RichText {
    text.strong().family(strong_family())
}

/// Names of pages and songs: the family of the role "display".
pub fn display(text: RichText) -> RichText {
    text.strong().family(display_family())
}

pub fn strong_family() -> FontFamily {
    FontFamily::Name("strong".into())
}

pub fn display_family() -> FontFamily {
    FontFamily::Name("display".into())
}

/// The fonts of a theme without its own, with the Phosphor icons. Regular glyphs work inside any
/// text; filled and bold ones need `fill_family()` / `bold_family()`.
pub fn default_fonts() -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    for (name, variant) in [
        ("phosphor-fill", egui_phosphor::Variant::Fill),
        ("phosphor-bold", egui_phosphor::Variant::Bold),
    ] {
        fonts.font_data.insert(name.into(), variant.font_data().into());
        // keep the default fonts as fallback so egui finds its replacement glyphs
        let mut family = vec![name.to_string()];
        family.extend(fonts.families[&FontFamily::Proportional].clone());
        fonts.families.insert(FontFamily::Name(name.into()), family);
    }
    for family in [strong_family(), display_family()] {
        let text = fonts.families[&FontFamily::Proportional].clone();
        fonts.families.insert(family, text);
    }
    fonts
}

pub fn setup_fonts(ctx: &egui::Context) {
    ctx.set_fonts(default_fonts());
}

/// Paint one icon glyph centred on `center`.
pub fn paint_icon(painter: &egui::Painter, center: egui::Pos2, glyph: &str, size: f32, color: Color32, family: FontFamily) {
    painter.text(center, Align2::CENTER_CENTER, glyph, FontId::new(size, family), color);
}

pub fn apply_theme(ctx: &egui::Context) {
    setup_fonts(ctx);
    apply_visuals(ctx);
}

/// Set egui's colours and spacing from the current theme (cheap; again whenever the accent moves).
pub fn apply_visuals(ctx: &egui::Context) {
    ctx.set_visuals(visuals(look()));

    ctx.style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(9.0, 7.0);
        style.spacing.button_padding = egui::vec2(14.0, 7.0);
        style.spacing.interact_size.y = 30.0;
        // thin floating scrollbars that only show while scrolling or hovered
        style.spacing.scroll = egui::style::ScrollStyle {
            bar_width: 6.0,
            floating_width: 2.0,
            bar_inner_margin: 4.0,
            bar_outer_margin: 2.0,
            dormant_background_opacity: 0.0,
            dormant_handle_opacity: 0.0,
            active_background_opacity: 0.0,
            interact_background_opacity: 0.0,
            active_handle_opacity: 0.45,
            interact_handle_opacity: 0.7,
            ..egui::style::ScrollStyle::floating()
        };
        style.interaction.selectable_labels = false;
        style.text_styles = [
            (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.5, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Heading, FontId::new(25.0, display_family())),
            (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
        ]
        .into();
    });
}

/// Gives egui's own controls in `ui` the colours of the look that is set now.
pub fn use_look(ui: &mut Ui) {
    let (l, popup) = (look(), popup_look());
    if l == popup {
        return;
    }
    let mut v = visuals(l);
    v.widgets.active.fg_stroke.color = l.text;
    // egui takes the frame of a popup from where it opens, and its content from the context.
    let popup = visuals(popup);
    v.window_fill = popup.window_fill;
    v.window_stroke = popup.window_stroke;
    v.popup_shadow = popup.popup_shadow;
    ui.style_mut().visuals = v;
}

fn visuals(l: Look) -> egui::Visuals {
    let is_duo = l.duo.is_some();
    let is_light = is_duo && luminance(l.background) > luminance(l.text);
    let mut v = if is_light { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = l.background;
    v.window_fill = l.panel_solid;
    v.extreme_bg_color = lerp_color(l.panel_solid, l.glare, 0.055);
    v.faint_bg_color = l.card;
    v.window_stroke = l.outline();
    v.window_corner_radius = l.round(14.0);
    v.menu_corner_radius = l.round(12.0);
    v.override_text_color = None;
    v.hyperlink_color = l.accent;
    v.warn_fg_color = l.warn;
    v.error_fg_color = l.danger;
    v.selection.bg_fill = l.accent_dim;
    v.selection.stroke = Stroke::new(1.0_f32, l.accent);
    let shadow = |alpha: u8| Color32::from_black_alpha(if is_light { alpha / 3 } else { alpha });
    if l.radius == 0.0 {
        v.handle_shape = egui::style::HandleShape::Rect { aspect_ratio: 0.5 };
    }
    v.window_shadow = egui::Shadow { offset: [0, 10], blur: 34, spread: 0, color: shadow(130) };
    v.popup_shadow = egui::Shadow { offset: [0, 8], blur: 26, spread: 0, color: shadow(120) };

    let radius = l.round(10.0);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = l.card;
    w.noninteractive.weak_bg_fill = l.card;
    w.noninteractive.bg_stroke = l.outline();
    w.noninteractive.corner_radius = radius;
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, l.text);

    w.inactive.bg_fill = l.card;
    w.inactive.weak_bg_fill = l.card;
    w.inactive.bg_stroke = l.outline();
    w.inactive.corner_radius = radius;
    w.inactive.fg_stroke = Stroke::new(1.0_f32, l.text);

    w.hovered.bg_fill = l.card_hover;
    w.hovered.weak_bg_fill = l.card_hover;
    w.hovered.bg_stroke = l.outline();
    w.hovered.corner_radius = radius;
    w.hovered.fg_stroke = Stroke::new(1.5_f32, l.text);

    // pressed: a lighter frosted surface. egui also takes bold text colour from here.
    w.active.bg_fill = with_alpha(l.glare, 42);
    w.active.weak_bg_fill = with_alpha(l.glare, 42);
    w.active.bg_stroke = Stroke::new(l.border, l.accent);
    w.active.corner_radius = radius;
    w.active.fg_stroke = Stroke::new(1.5_f32, l.glare);

    w.open.bg_fill = l.card_hover;
    w.open.weak_bg_fill = l.card_hover;
    w.open.bg_stroke = Stroke::new(l.border, l.menu_edge);
    w.open.corner_radius = radius;
    w.open.fg_stroke = Stroke::new(1.0_f32, l.text);

    if is_duo {
        // egui fades what is disabled towards this one.
        w.noninteractive.weak_bg_fill = l.background.blend(l.card);
        w.active.fg_stroke.color = l.text;
        v.text_cursor.stroke.color = l.text;
        v.code_bg_color = l.code_ground;
    }
    v
}

/// Selected entries in lists and dropdowns: bright green with dark text.
/// (Text selection keeps the dim green, as egui does not recolour selected text.)
pub fn green_selection(ui: &mut Ui) {
    let v = ui.visuals_mut();
    v.selection.bg_fill = look().accent;
    v.selection.stroke = Stroke::new(1.0_f32, look().on_accent);
}

/// A round flat icon button, drawn inside `rect`.
pub fn round_icon_button(ui: &mut Ui, id: egui::Id, rect: Rect, icon: &str) -> Response {
    let l = look();
    let resp = ui.interact(rect, id, Sense::click());
    pointer_on_hover(&resp);
    if resp.hovered() {
        disc(ui.painter(), rect.center(), rect.width() / 2.0, l.card_hover);
    }
    let color = if resp.hovered() { l.text } else { l.text_dim };
    paint_icon(ui.painter(), rect.center(), icon, 18.0, color, FontFamily::Proportional);
    resp
}

/// A key cap for shortcut hints.
pub fn keycap(ui: &mut Ui, key: &str) {
    let l = look();
    egui::Frame::new()
        .fill(l.card_hover)
        .stroke(Stroke::new(l.border, l.line))
        .corner_radius(l.round(5.0))
        .inner_margin(egui::Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(key).size(12.0).color(l.text));
        });
}

/// A highlighted row (current track): frosted surface with an accent bar.
pub fn paint_current_row(painter: &egui::Painter, rect: Rect) {
    let l = look();
    painter.rect_filled(rect, l.round(10.0), l.card_hover);
    painter.rect_filled(
        Rect::from_min_size(
            egui::pos2(rect.left(), rect.top() + 10.0),
            egui::vec2(3.0, rect.height() - 20.0),
        ),
        l.round(2.0),
        l.accent,
    );
}

/// How often a window is drawn in which nothing moves or that nobody sees: the app handles its events then.
pub const IDLE_REPAINT: Duration = Duration::from_millis(500);

fn hidden_id() -> egui::Id {
    egui::Id::new("window-is-hidden")
}

/// Whether nobody can see the window now. It holds until the next call.
pub fn set_hidden(ctx: &egui::Context, is_hidden: bool) {
    ctx.data_mut(|data| data.insert_temp(hidden_id(), is_hidden));
}

fn is_hidden(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp(hidden_id())).unwrap_or(false)
}

fn least_gap_id() -> egui::Id {
    egui::Id::new("least-gap")
}

/// The least time from one frame to the next for what keeps moving. It holds until the next call.
pub fn set_least_gap(ctx: &egui::Context, gap: Duration) {
    ctx.data_mut(|data| data.insert_temp(least_gap_id(), gap));
}

fn is_covered_id() -> egui::Id {
    egui::Id::new("pointer-is-covered")
}

/// Whether the pointer is over a picture that lies over the view. egui knows nothing of it: it is in no layer.
pub fn set_covered(ctx: &egui::Context, is_covered: bool) {
    ctx.data_mut(|data| data.insert_temp(is_covered_id(), is_covered));
}

pub fn is_covered(ui: &Ui) -> bool {
    ui.layer_id() == egui::LayerId::background() && ui.data(|data| data.get_temp(is_covered_id()).unwrap_or(false))
}

/// `Ui::rect_contains_pointer`, for what is drawn in a view.
pub fn is_pointed_at(ui: &Ui, rect: egui::Rect) -> bool {
    !is_covered(ui) && ui.rect_contains_pointer(rect)
}

/// The times of the last two frames that asked for the next one at once, the later one last.
#[derive(Clone, Copy, Default)]
struct MovedAt([Option<f64>; 2]);

fn moved_at_id() -> egui::Id {
    egui::Id::new("moved-at")
}

/// Draws the window again after this time, or at once if it is zero. For everything that keeps moving: in a
/// hidden window and in the flood it comes less often.
pub fn repaint_in(ctx: &egui::Context, after: Duration) {
    if after.is_zero() {
        let now = Some(ctx.input(|input| input.time));
        ctx.data_mut(|data| {
            let MovedAt(times) = data.get_temp_mut_or_default(moved_at_id());
            if times[1] != now {
                *times = [times[1], now];
            }
        });
    }
    let after = after.max(ctx.data(|data| data.get_temp(least_gap_id())).unwrap_or_default());
    let after = if is_hidden(ctx) { after.max(IDLE_REPAINT) } else { after };
    if after.is_zero() {
        ctx.request_repaint();
        return;
    }
    // egui 0.31 takes the predicted time of one frame off every delay.
    let taken_off = Duration::try_from_secs_f32(ctx.input(|input| input.predicted_dt)).unwrap_or_default();
    ctx.request_repaint_after(after.saturating_add(taken_off));
}

/// The seconds since the last frame, for what moves at a speed of its own and is drawn with [`repaint_in`]:
/// egui's `stable_dt` is always one picture of the screen there. A pause counts as one such frame, so that nothing jumps after it.
pub fn frame_time(ctx: &egui::Context) -> f32 {
    ctx.input(|input| if input.unstable_dt <= 0.1 { input.unstable_dt } else { input.predicted_dt })
}

/// The seconds since the last frame, for what glides to a goal, asks [`repaint_in`] for the next frame at once
/// and rests in between. After a rest it is one frame of the screen; egui's `stable_dt` is the whole rest if another
/// thread woke the window. At most 0.2, because a window without focus may get a frame every 150 ms.
pub fn glide_time(ctx: &egui::Context) -> f32 {
    let MovedAt(times) = ctx.data(|data| data.get_temp(moved_at_id())).unwrap_or_default();
    ctx.input(|input| {
        let last_frame = input.time - f64::from(input.unstable_dt);
        let has_moved = times.into_iter().flatten().any(|at| (at - last_frame).abs() < 1e-3);
        if has_moved { input.unstable_dt.min(0.2) } else { input.predicted_dt }
    })
}

pub fn spinner(ui: &mut Ui) -> Response {
    let (size, color) = (ui.spacing().interact_size.y, ui.visuals().strong_text_color());
    small_spinner(ui, size, color)
}

/// Looks like egui's own, which draws at full speed wherever it is.
pub fn small_spinner(ui: &mut Ui, size: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::new(egui::WidgetType::ProgressIndicator));
    if !is_hidden(ui.ctx()) && ui.is_rect_visible(rect) {
        repaint_in(ui.ctx(), Duration::ZERO);
        let time = ui.input(|input| input.time);
        let start = time * std::f64::consts::TAU;
        let end = start + 240_f64.to_radians() * time.sin();
        let points = (0..20).map(|i| {
            let (sin, cos) = egui::lerp(start..=end, f64::from(i) / 20.0).sin_cos();
            rect.center() + (size / 2.0 - 2.0) * egui::vec2(cos as f32, sin as f32)
        });
        ui.painter().add(egui::Shape::line(points.collect(), Stroke::new(3.0_f32, color)));
    }
    response
}

/// Everything that paints a cover into a view calls this, with where exactly it lies: the flood leaves
/// the cover its colours.
pub fn note_cover(ui: &Ui, rect: Rect, radius: egui::CornerRadius) {
    if look().is_flooded && ui.layer_id() == egui::LayerId::background() && ui.opacity() > 0.0 {
        let hole = Hole { rect, radius: f32::from(radius.nw), clip: ui.clip_rect() };
        ui.data_mut(|data| data.get_temp_mut_or_default::<Vec<Hole>>(covers_id()).push(hole));
    }
}

/// The covers since the last call.
pub fn take_covers(ctx: &egui::Context) -> Vec<Hole> {
    ctx.data_mut(|data| data.remove_temp(covers_id())).unwrap_or_default()
}

fn covers_id() -> egui::Id {
    egui::Id::new("covers")
}

/// The wheel's movement as egui's own step would give it, whatever the scroll speed is set to:
/// for controls that turn by the wheel instead of scrolling.
pub fn wheel_turn(ctx: &egui::Context, points: f32) -> f32 {
    points * crate::config::WHEEL_STEP / ctx.options(|o| o.line_scroll_speed).max(1.0)
}

pub fn pointer_on_hover(resp: &Response) {
    if resp.hovered() {
        resp.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

// ------------------------------------------------------------------- icons

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Prev,
    Next,
    Shuffle,
    /// Repeat; `true` when repeating a single track.
    Repeat(bool),
    Queue,
    More,
    Grow,
    Shrink,
}

impl Icon {
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Prev => icons::SKIP_BACK,
            Self::Next => icons::SKIP_FORWARD,
            Self::Shuffle => icons::SHUFFLE,
            Self::Repeat(true) => icons::REPEAT_ONCE,
            Self::Repeat(false) => icons::REPEAT,
            Self::Queue => icons::QUEUE,
            Self::More => icons::DOTS_THREE,
            Self::Grow => icons::ARROWS_OUT_SIMPLE,
            Self::Shrink => icons::ARROWS_IN_SIMPLE,
        }
    }
}

pub const ICON_BUTTON: f32 = 30.0;
pub const BUTTON_ICON: f32 = ICON_BUTTON * 0.68;
pub const PLAY_BUTTON: f32 = 42.0;
pub const PLAY_ICON: f32 = PLAY_BUTTON * 0.46;

/// A flat transport icon button.
pub fn icon_button(ui: &mut Ui, icon: Icon, active: bool) -> Response {
    let (_, resp) = ui.allocate_exact_size(egui::Vec2::splat(ICON_BUTTON), Sense::click());
    pointer_on_hover(&resp);
    paint_icon_button(ui, &resp, icon, active);
    resp
}

pub fn paint_icon_button(ui: &Ui, resp: &Response, icon: Icon, active: bool) {
    let l = look();
    let color = if active || resp.is_pointer_button_down_on() {
        l.accent
    } else if resp.hovered() {
        l.text
    } else {
        l.text_dim
    };
    let family = if matches!(icon, Icon::Prev | Icon::Next) { fill_family() } else { bold_family() };
    paint_icon(ui.painter(), resp.rect.center(), icon.glyph(), BUTTON_ICON, color, family);
}

/// The side of a [`plain_button`].
pub const PLAIN_BUTTON: f32 = 42.0;
pub const PLAIN_ICON: f32 = 21.0;

/// An icon without a circle. What is on has a line below it, because in two colours nothing else would tell;
/// a heart is filled instead.
pub fn plain_button(ui: &mut Ui, icon: &str, is_on: bool) -> Response {
    let (_, resp) = ui.allocate_exact_size(egui::Vec2::splat(PLAIN_BUTTON), Sense::click());
    paint_plain_button(ui, &resp, icon, is_on);
    resp
}

pub fn paint_plain_button(ui: &Ui, resp: &Response, icon: &str, is_on: bool) {
    let l = look();
    let center = resp.rect.center();
    if resp.enabled() {
        pointer_on_hover(resp);
        if resp.is_pointer_button_down_on() || resp.hovered() {
            disc(ui.painter(), center, PLAIN_BUTTON / 2.0, if resp.is_pointer_button_down_on() { l.accent_dim } else { l.card_hover });
        }
    }
    let is_heart = icon == icons::HEART;
    let family = if is_heart && !is_on { FontFamily::Proportional } else { fill_family() };
    let color = if !resp.enabled() { l.text_weak } else if is_on { l.accent } else { l.text };
    paint_icon(ui.painter(), center, icon, PLAIN_ICON, color, family);
    if is_on && !is_heart {
        let line = Rect::from_center_size(center + egui::vec2(0.0, 15.0), egui::vec2(12.0, 2.0));
        ui.painter().rect_filled(line, 0.0, color);
    }
}

/// A filled circle, as square as the theme's corners are.
pub fn disc(painter: &egui::Painter, center: egui::Pos2, radius: f32, fill: Color32) {
    let l = look();
    if l.radius >= 16.0 {
        painter.circle_filled(center, radius, fill);
    } else {
        painter.rect_filled(Rect::from_center_size(center, egui::Vec2::splat(radius * 2.0)), l.disc(radius), fill);
    }
}

/// The round primary play/pause button.
pub fn play_button(ui: &mut Ui, playing: bool) -> Response {
    let l = look();
    let size = PLAY_BUTTON;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), Sense::click());
    pointer_on_hover(&resp);
    let (fill, ink) = if resp.is_pointer_button_down_on() {
        (l.accent, l.on_accent)
    } else if resp.hovered() {
        (if l.duo.is_some() { l.lit(l.text, 0.15) } else { l.glare }, l.background)
    } else {
        (l.text, l.background)
    };
    let p = ui.painter();
    disc(p, rect.center(), size * 0.5, fill);
    let glyph = if playing { icons::PAUSE } else { icons::PLAY };
    paint_icon(p, rect.center(), glyph, PLAY_ICON, l.ink(ink, fill), fill_family());
    resp
}

/// What an [`action_button`] takes up that has all the room it needs.
pub fn action_button_size(ui: &Ui, icon: &str, label: &str) -> egui::Vec2 {
    action_button_in(ui, icon, label, f32::INFINITY)
}

fn action_button_in(ui: &Ui, icon: &str, label: &str, room: f32) -> egui::Vec2 {
    let beside = 32.0 + if icon.is_empty() { 0.0 } else { 24.0 };
    let width = one_line(ui.painter(), label, 14.0, look().text, room - beside).size().x;
    egui::vec2(width + beside, 36.0)
}

/// A rounded text button with an optional leading icon.
pub fn action_button(ui: &mut Ui, icon: &str, label: &str, primary: bool) -> Response {
    action_button_with(ui, Sense::click(), icon, label, primary)
}

pub fn action_button_with(ui: &mut Ui, sense: Sense, icon: &str, label: &str, primary: bool) -> Response {
    paint_action_button(ui, None, sense, icon, label, primary, primary)
}

/// An [`action_button`] for something that is on or off, which its icon shows.
pub fn toggle_button(ui: &mut Ui, icon: &str, label: &str, is_on: bool) -> Response {
    paint_action_button(ui, None, Sense::click(), icon, label, false, is_on)
}

/// A [`toggle_button`] that stays the same one whatever is drawn before it.
pub fn toggle_button_with_id(ui: &mut Ui, id: egui::Id, icon: &str, label: &str, is_on: bool) -> Response {
    paint_action_button(ui, Some(id), Sense::click(), icon, label, false, is_on)
}

fn paint_action_button(ui: &mut Ui, id: Option<egui::Id>, sense: Sense, icon: &str, label: &str, primary: bool, is_filled: bool) -> Response {
    let l = look();
    let icon_w = if icon.is_empty() { 0.0 } else { 24.0 };
    let room = ui.max_rect().width() - icon_w - 32.0;
    let size = action_button_in(ui, icon, label, ui.max_rect().width());
    let (rect, resp) = match id {
        Some(id) => {
            let (_, rect) = ui.allocate_space(size);
            (rect, ui.interact(rect, id, sense))
        }
        None => ui.allocate_exact_size(size, sense),
    };
    let enabled = ui.is_enabled();
    if enabled {
        pointer_on_hover(&resp);
    }
    let (fill, ink) = match (enabled, primary, resp.hovered()) {
        (false, _, _) => (l.card, l.text_dim),
        (true, true, false) => (l.accent, l.on_accent),
        (true, true, true) => (l.lit(l.accent, 0.25), l.on_accent),
        (true, false, false) => (l.card, l.text),
        (true, false, true) => (l.card_hover, l.text),
    };
    let ink = if fill.is_opaque() { l.ink(ink, fill) } else { ink };
    let galley = one_line(ui.painter(), label, 14.0, ink, room);
    let p = ui.painter();
    p.rect_filled(rect, l.pill(rect.height()), fill);
    let mut x = rect.left() + 16.0;
    if !icon.is_empty() {
        let family = if is_filled { fill_family() } else { FontFamily::Proportional };
        paint_icon(p, egui::pos2(x + 8.0, rect.center().y), icon, 17.0, ink, family);
        x += icon_w;
    }
    p.galley(egui::pos2(x, rect.center().y - galley.size().y * 0.5), galley, ink);
    resp
}

/// `text`, which ends in "…" if it is wider than `room`: the fonts of a theme can have letters several times as
/// wide as today's.
fn one_line(painter: &egui::Painter, text: &str, size: f32, color: Color32, room: f32) -> std::sync::Arc<egui::Galley> {
    let font = FontId::proportional(size);
    let line = painter.layout_no_wrap(text.to_owned(), font.clone(), color);
    if line.size().x <= room {
        return line;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(0.0));
    painter.layout_job(job)
}

/// Two buttons, the first one only when `ok`: (first clicked, second clicked). Each has at most half the row.
pub fn two_buttons(ui: &mut Ui, first: RichText, ok: bool, second: &str) -> (bool, bool) {
    let space = ui.spacing();
    let room = (ui.available_width() - space.item_spacing.x) / 2.0 - 2.0 * space.button_padding.x;
    let button = |ui: &Ui, text: RichText| {
        egui::Button::new(egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Truncate), room, TextStyle::Button))
    };
    ui.horizontal(|ui| {
        let first = button(ui, first);
        let first = ui.add_enabled(ok, first).clicked();
        let second = button(ui, second.into());
        (first && ok, ui.add(second).clicked())
    })
    .inner
}

/// What a dialog says and asks. It scrolls where the window has no room for it with the buttons below it.
pub fn above_buttons<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let window = ui.ctx().screen_rect().height();
    let margins = 2.0 * (DIALOG_MARGIN + look().border);
    let buttons = ui.text_style_height(&TextStyle::Button) + 2.0 * ui.spacing().button_padding.y;
    let gap = 10.0 + 2.0 * ui.spacing().item_spacing.y;
    let room = window - margins - buttons.max(ui.spacing().interact_size.y) - gap;
    let width = ui.available_width();
    let area = egui::ScrollArea::both().max_height(room).min_scrolled_height(0.0).auto_shrink([false, true]);
    area.show(ui, |ui| {
        ui.set_width(width);
        add(ui)
    })
    .inner
}

pub const DIALOG_MARGIN: f32 = 20.0;

/// Fill and edge of the glass controls (header buttons, tabs): the panel glass with a breath of
/// the accent, more when hovered or selected.
pub fn glass_colors(hovered: bool, active: bool) -> (Color32, Color32) {
    let l = look();
    let glow = if active { 0.26 } else if hovered { 0.17 } else { 0.08 };
    let opacity = if l.duo.is_some() { 255 } else if hovered || active { 238 } else { 220 };
    let fill = with_alpha(lerp_color(l.panel_solid, l.accent, glow), opacity);
    let edge = if active {
        with_alpha(l.accent, 160)
    } else if hovered {
        with_alpha(l.accent, 100)
    } else {
        with_alpha(lerp_color(l.glare, l.accent, 0.5), 56)
    };
    (fill, edge)
}

/// A text field in the look of the search capsule: a glass field with a rounded edge that lights up
/// in the accent when it has the focus. `rows` 1 is a single line; `width` may be infinite.
#[allow(clippy::too_many_arguments)]
pub fn glass_input(ui: &mut Ui, id: egui::Id, text: &mut String, hint: &str, width: f32, rows: usize, font_size: f32) -> Response {
    glass_field(ui, id, text, hint, width, rows, font_size, false)
}

/// A one-line field like `glass_input` whose text is shown as dots (tokens, passwords).
pub fn glass_secret(ui: &mut Ui, id: egui::Id, text: &mut String, hint: &str, width: f32) -> Response {
    glass_field(ui, id, text, hint, width, 1, 14.5, true)
}

#[allow(clippy::too_many_arguments, reason = "the two public forms above keep the calls short")]
fn glass_field(ui: &mut Ui, id: egui::Id, text: &mut String, hint: &str, width: f32, rows: usize, font_size: f32, password: bool) -> Response {
    let l = look();
    let single = rows <= 1;
    let height = if single { (font_size + 24.0).max(40.0) } else { rows as f32 * (font_size + 8.0) + 22.0 };
    let width = if width.is_finite() { width } else { ui.available_width() };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
    let focused = ui.memory(|m| m.has_focus(id));
    let hovered = ui.rect_contains_pointer(rect);

    // a little lighter than the glass around it, with the accent seeping in while typing
    let base = lerp_color(l.panel_solid, l.glare, 0.055);
    let fill = with_alpha(lerp_color(base, l.accent, if focused { 0.09 } else { 0.0 }), 250);
    let under = l.background.blend(fill);
    let (stroke, edge) = if focused {
        (1.5_f32, with_alpha(l.accent, 210))
    } else if hovered {
        (l.border, with_alpha(l.accent, 100))
    } else {
        (l.border, glass_colors(false, false).1)
    };
    let radius = l.round(12.0);
    ui.painter().rect_filled(rect, radius, fill);
    ui.painter().rect_stroke(rect, radius, Stroke::new(stroke, edge), egui::StrokeKind::Inside);

    let inner = rect.shrink2(egui::vec2(14.0, if single { 0.0 } else { 10.0 }));
    let edit = if single { egui::TextEdit::singleline(text) } else { egui::TextEdit::multiline(text).desired_rows(rows) };
    let back = ui.interact(rect, id.with("frame"), Sense::click());
    let resp = ui.put(
        inner,
        edit.id(id)
            .password(password)
            .frame(false)
            .text_color(l.ink(l.text, under))
            .hint_text(RichText::new(hint).color(l.ink(l.text_dim, under)))
            .font(FontId::proportional(font_size))
            .margin(egui::vec2(0.0, 0.0))
            .vertical_align(if single { egui::Align::Center } else { egui::Align::Min })
            .desired_width(inner.width()),
    );
    if back.clicked() {
        resp.request_focus();
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
    resp
}

/// An on/off switch: a capsule whose knob slides to the right when on.
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    let l = look();
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(42.0, 24.0), Sense::click());
    let enabled = ui.is_enabled();
    if enabled {
        pointer_on_hover(&resp);
    }
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.14);
    let off = lerp_color(l.panel_solid, l.glare, if resp.hovered() { 0.17 } else { 0.11 });
    let mut fill = lerp_color(off, l.accent, t);
    let mut knob = if l.duo.is_some() { lerp_color(l.text_dim, l.on_accent, t) } else { lerp_color(l.text_dim, l.glare, 0.35 + 0.65 * t) };
    // egui fades what is disabled too, and on a light ground makes translucent colours white.
    if !enabled && l.duo.is_none() {
        fill = with_alpha(fill, 110);
        knob = with_alpha(knob, 140);
    }
    let p = ui.painter();
    let radius = l.pill(rect.height());
    p.rect_filled(rect, radius, fill);
    if t < 0.99 {
        p.rect_stroke(rect, radius, Stroke::new(l.border, with_alpha(l.edge, ((1.0 - t) * 255.0) as u8)), egui::StrokeKind::Inside);
    }
    let x = egui::lerp((rect.left() + 12.0)..=(rect.right() - 12.0), t);
    let knob_rect = Rect::from_center_size(egui::pos2(x, rect.center().y), egui::vec2(17.0, 17.0));
    p.rect_filled(knob_rect, l.pill(knob_rect.height()), knob);
    resp
}

/// A glass button with an icon and a label, the height of the segmented control.
pub fn glass_button(ui: &mut Ui, icon: &str, label: &str) -> Response {
    let l = look();
    let icon_w = if icon.is_empty() { 0.0 } else { 26.0 };
    let room = ui.max_rect().width() - icon_w - 34.0;
    let text_w = one_line(ui.painter(), label, 14.0, l.text, room).size().x;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(text_w + icon_w + 34.0, 38.0), Sense::click());
    pointer_on_hover(&resp);
    let (fill, edge) = glass_colors(resp.hovered(), false);
    let p = ui.painter();
    let radius = l.pill(rect.height());
    p.rect_filled(rect, radius, fill);
    p.rect_stroke(rect, radius, Stroke::new(l.border, edge), egui::StrokeKind::Inside);
    let ink = l.ink(lerp_color(l.text, l.accent, if resp.hovered() { 0.5 } else { 0.3 }), l.background.blend(fill));
    let mut x = rect.left() + 17.0;
    if !icon.is_empty() {
        paint_icon(p, egui::pos2(x + 8.0, rect.center().y), icon, 17.0, ink, FontFamily::Proportional);
        x += icon_w;
    }
    let galley = one_line(p, label, 14.0, ink, room);
    p.galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, ink);
    resp
}

pub const SEGMENT: f32 = 14.0;

fn segment_widths(ui: &Ui, labels: &[&str]) -> Vec<f32> {
    let font = FontId::proportional(SEGMENT);
    labels
        .iter()
        .map(|label| ui.painter().layout_no_wrap((*label).to_string(), font.clone(), look().text).size().x + 34.0)
        .collect()
}

fn capsule_size(widths: &[f32]) -> egui::Vec2 {
    egui::vec2(widths.iter().sum::<f32>() + 6.0, 38.0)
}

pub fn segmented_size(ui: &Ui, labels: &[&str]) -> egui::Vec2 {
    capsule_size(&segment_widths(ui, labels))
}

/// Tabs in one glass capsule; the highlight slides to the chosen one. Returns the index clicked.
pub fn segmented(ui: &mut Ui, id: egui::Id, labels: &[&str], selected: impl Into<Option<usize>>) -> Option<usize> {
    segmented_without(ui, id, labels, selected, None)
}

/// `without` is one that cannot be chosen, and why.
pub fn segmented_without(ui: &mut Ui, id: egui::Id, labels: &[&str], selected: impl Into<Option<usize>>, without: Option<(usize, &str)>) -> Option<usize> {
    let segments = segments(ui, id, labels, selected.into(), |i| without.is_some_and(|(at, _)| at == i), Sense::hover());
    if let Some((segment, why)) = without.and_then(|(at, why)| Some((segments.get(at)?.clone(), why))) {
        segment.on_hover_text(why);
    }
    segments.iter().position(Response::clicked)
}

/// As [`segmented`], with those greyed that are `off`. What the pointer does to each of them.
/// The greyed ones answer to `off_sense`: with [`Sense::click`] the keys reach them too.
pub fn segments(ui: &mut Ui, id: egui::Id, labels: &[&str], selected: Option<usize>, is_off: impl Fn(usize) -> bool, off_sense: Sense) -> Vec<Response> {
    let l = look();
    let font = FontId::proportional(SEGMENT);
    let widths = segment_widths(ui, labels);
    let (rect, _) = ui.allocate_exact_size(capsule_size(&widths), Sense::hover());
    let (fill, edge) = glass_colors(false, false);
    let p = ui.painter();
    p.rect_filled(rect, l.pill(rect.height()), fill);
    p.rect_stroke(rect, l.pill(rect.height()), Stroke::new(l.border, edge), egui::StrokeKind::Inside);

    // where each segment is, and the highlight gliding to the chosen one
    let mut x = rect.left() + 3.0;
    let slots: Vec<Rect> = widths
        .iter()
        .map(|w| {
            let r = Rect::from_min_size(egui::pos2(x, rect.top() + 3.0), egui::vec2(*w, 32.0));
            x += w;
            r
        })
        .collect();
    // what glides is the place in the row, not a position on the screen: the highlight is put
    // where the segments are now, so it moves along with a window that changes size at once
    // instead of catching up with it (or starting from where it was last time)
    let last = slots.len().saturating_sub(1);
    let mark = selected.map_or(Rect::NOTHING, |selected| {
        let at = ui.ctx().animate_value_with_time(id.with("at"), selected.min(last) as f32, 0.18);
        match (slots.get(at.floor() as usize), slots.get(at.ceil() as usize)) {
            (Some(a), Some(b)) => {
                let f = at - at.floor();
                Rect::from_min_max(
                    egui::pos2(egui::lerp(a.left()..=b.left(), f), a.top()),
                    egui::pos2(egui::lerp(a.right()..=b.right(), f), a.bottom()),
                )
            }
            _ => rect,
        }
    });
    let mark_fill = with_alpha(lerp_color(l.panel_solid, l.accent, 0.34), 255);
    if selected.is_some() {
        let p = ui.painter();
        p.rect_filled(mark, l.pill(mark.height()), mark_fill);
        p.rect_stroke(mark, l.pill(mark.height()), Stroke::new(l.border, with_alpha(l.accent, 150)), egui::StrokeKind::Inside);
    }

    let mut segments = Vec::with_capacity(slots.len());
    for (i, (slot, label)) in slots.iter().zip(labels).enumerate() {
        let under = if mark.contains(slot.center()) { mark_fill } else { l.background.blend(fill) };
        if is_off(i) {
            let resp = ui.interact(*slot, id.with(i), off_sense);
            focus_ring(ui, &resp, l.pill(slot.height()));
            segments.push(resp);
            let ink = l.ink(l.text_dim, under).gamma_multiply(0.6);
            ui.painter().text(slot.center(), Align2::CENTER_CENTER, *label, font.clone(), ink);
            continue;
        }
        let resp = ui.interact(*slot, id.with(i), Sense::click());
        pointer_on_hover(&resp);
        focus_ring(ui, &resp, l.pill(slot.height()));
        let ink = if selected == Some(i) {
            l.accent
        } else if resp.hovered() {
            l.text
        } else {
            l.text_dim
        };
        let ink = l.ink(ink, under);
        ui.painter().text(slot.center(), Align2::CENTER_CENTER, *label, font.clone(), ink);
        segments.push(resp);
    }
    segments
}

/// Shows that the keys act on this control.
pub fn focus_ring(ui: &Ui, resp: &Response, corners: egui::CornerRadius) {
    if resp.has_focus() {
        ui.painter().rect_stroke(resp.rect, corners, Stroke::new(2.0_f32, look().accent), egui::StrokeKind::Inside);
    }
}

/// The small accent badge for what is still being tried out.
pub fn beta(ui: &mut Ui) -> Response {
    let l = look();
    let font = FontId::proportional(9.5);
    let text = ui.painter().layout_no_wrap("BETA".to_string(), font, l.on_accent);
    let (rect, resp) = ui.allocate_exact_size(text.size() + egui::vec2(10.0, 4.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, l.pill(rect.height()), l.accent);
    p.galley(rect.center() - text.size() / 2.0, text, l.on_accent);
    resp
}

/// A compact toggle pill with a text label.
pub fn pill(ui: &mut Ui, label: &str, active: bool, width: f32) -> Response {
    let l = look();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 24.0), Sense::click());
    pointer_on_hover(&resp);
    let (fill, text) = if active {
        (l.accent, l.on_accent)
    } else if resp.hovered() {
        (l.card_hover, l.text)
    } else {
        (l.card, l.text_dim)
    };
    let p = ui.painter();
    p.rect_filled(rect, l.pill(rect.height()), fill);
    let galley = one_line(p, label, 12.5, text, rect.width() - 8.0);
    p.galley(rect.center() - galley.size() / 2.0, galley, text);
    resp
}

/// A full-width sidebar entry with an accent bar when selected.
pub fn nav_item(ui: &mut Ui, icon: &str, label: &str, selected: bool, badge: Option<&str>) -> Response {
    let l = look();
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 36.0),
        Sense::click(),
    );
    pointer_on_hover(&resp);
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, l.round(10.0), l.card_hover);
        p.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(rect.left(), rect.top() + 8.0),
                egui::vec2(3.0, rect.height() - 16.0),
            ),
            l.round(2.0),
            l.accent,
        );
    } else if resp.hovered() {
        p.rect_filled(rect, l.round(10.0), l.card);
    }
    let ink = if selected { l.text } else { l.text_dim };
    paint_icon(
        p,
        egui::pos2(rect.left() + 26.0, rect.center().y),
        icon,
        18.0,
        if selected { l.accent } else { ink },
        FontFamily::Proportional,
    );
    let galley = one_line(p, label, 14.5, ink, rect.width() - 54.0);
    p.galley(egui::pos2(rect.left() + 46.0, rect.center().y - galley.size().y / 2.0), galley, ink);
    if let Some(badge) = badge {
        let galley = p.layout_no_wrap(badge.to_string(), FontId::proportional(10.5), l.on_accent);
        let size = galley.size() + egui::vec2(10.0, 4.0);
        let r = egui::Rect::from_center_size(
            egui::pos2(rect.right() - size.x * 0.5 - 8.0, rect.center().y),
            size,
        );
        p.rect_filled(r, l.pill(r.height()), l.accent);
        p.galley(r.center() - galley.size() * 0.5, galley, l.on_accent);
    }
    resp
}

/// A thin horizontal slider on a normalised 0‥1 value (seek bar, volume).
pub fn thin_slider(ui: &mut Ui, value: &mut f32, width: f32) -> Response {
    let l = look();
    let (rect, mut resp) = ui.allocate_exact_size(egui::vec2(width, 20.0), Sense::click_and_drag());
    pointer_on_hover(&resp);
    let pad = 7.0;
    let track_w = (rect.width() - pad * 2.0).max(1.0);
    if resp.dragged() || resp.drag_started() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - rect.left() - pad) / track_w).clamp(0.0, 1.0);
            if (t - *value).abs() > f32::EPSILON {
                *value = t;
                resp.mark_changed();
            }
        }
    }
    let t = value.clamp(0.0, 1.0);
    let y = rect.center().y;
    let x0 = rect.left() + pad;
    let x1 = x0 + track_w * t;
    let active = resp.hovered() || resp.dragged();
    let p = ui.painter();
    p.rect_filled(
        egui::Rect::from_min_max(egui::pos2(x0, y - 2.0), egui::pos2(x0 + track_w, y + 2.0)),
        l.round(2.0),
        l.line,
    );
    p.rect_filled(
        egui::Rect::from_min_max(egui::pos2(x0, y - 2.0), egui::pos2(x1.max(x0), y + 2.0)),
        l.round(2.0),
        if active { l.accent } else { l.text_dim },
    );
    if active {
        disc(p, egui::pos2(x1, y), 6.0, l.text);
    }
    resp
}

pub fn progress(done: f32) -> egui::ProgressBar {
    let height = 30.0;
    let radius = (height / 2.0 * look().radius / 16.0).min(height / 2.0);
    egui::ProgressBar::new(done).desired_height(height).corner_radius(radius)
}

/// A lightweight card frame.
pub fn card() -> egui::Frame {
    let l = look();
    egui::Frame::new()
        .fill(l.card)
        .stroke(l.outline())
        .corner_radius(l.round(14.0))
        .inner_margin(egui::Margin::same(14))
}

/// A heart, either filled or as an outline.
pub fn paint_heart(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32, filled: bool) {
    let FontId { size, family } = heart_font(size, filled);
    paint_icon(painter, center, icons::HEART, size, color, family);
}

pub fn heart_font(size: f32, filled: bool) -> FontId {
    FontId::new(size * 1.15, if filled { fill_family() } else { FontFamily::Proportional })
}

pub fn explicit_mark_width(height: f32) -> f32 {
    height
}

/// The "E" of an explicit song. It senses no click, so that one on it is one on what lies below.
pub fn explicit_mark(ui: &mut Ui, id: egui::Id, left_center: egui::Pos2, height: f32) -> Rect {
    let l = look();
    let rect = Rect::from_min_size(left_center - egui::vec2(0.0, height / 2.0), egui::vec2(explicit_mark_width(height), height));
    let painter = ui.painter();
    painter.rect_stroke(rect, l.round(3.0), Stroke::new(1.0_f32, l.text_dim), egui::StrokeKind::Inside);
    let letter = painter.layout_no_wrap("E".into(), FontId::new(height * 0.75, strong_family()), l.text_dim);
    // centred by its ink, not by the line it stands on
    painter.galley(rect.center() - letter.mesh_bounds.center().to_vec2(), letter, l.text_dim);
    ui.interact(rect, id, Sense::hover()).on_hover_text("Explicit");
    rect
}

/// A round heart toggle button.
pub fn heart_button(ui: &mut Ui, liked: bool, size: f32, enabled: bool) -> Response {
    let l = look();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size + 8.0, size + 8.0), Sense::click());
    if enabled {
        pointer_on_hover(&resp);
    }
    let color = if !enabled {
        l.line
    } else if liked {
        l.accent
    } else if resp.hovered() {
        l.text
    } else {
        l.text_dim
    };
    paint_heart(ui.painter(), rect.center(), size, color, liked);
    resp
}

#[cfg(test)]
mod repaint_tests {
    use super::*;

    /// How long egui lets the window wait after `ask`, once nothing else wants a frame.
    fn delay_after(ask: impl Fn(&egui::Context)) -> Duration {
        let ctx = egui::Context::default();
        for _ in 0..5 {
            let _ = ctx.run(egui::RawInput::default(), |_| {});
        }
        let (send, asked) = std::sync::mpsc::channel();
        ctx.set_request_repaint_callback(move |info| send.send(info.delay).unwrap());
        let _ = ctx.run(egui::RawInput::default(), |ctx| ask(ctx));
        asked.try_iter().min().unwrap_or(Duration::MAX)
    }

    #[track_caller]
    fn assert_about(delay: Duration, wanted: Duration) {
        assert!(delay.abs_diff(wanted) <= Duration::from_millis(1), "{delay:?} instead of {wanted:?}");
    }

    #[test]
    fn a_redraw_comes_when_it_was_asked_for() {
        // egui 0.31 takes one predicted frame off the delay
        for wanted in [10, 33, 150].map(Duration::from_millis) {
            assert_about(delay_after(|ctx| repaint_in(ctx, wanted)), wanted);
        }
        assert_eq!(delay_after(|ctx| repaint_in(ctx, Duration::ZERO)), Duration::ZERO);
    }

    #[test]
    fn a_hidden_window_is_not_drawn_sooner_than_in_half_a_second() {
        let in_hidden = |after| {
            delay_after(|ctx| {
                set_hidden(ctx, true);
                repaint_in(ctx, after);
            })
        };
        for after in [0, 33, 500].map(Duration::from_millis) {
            assert_about(in_hidden(after), Duration::from_millis(500));
        }
        assert_about(in_hidden(Duration::from_secs(3)), Duration::from_secs(3));
        let is_back = delay_after(|ctx| {
            set_hidden(ctx, true);
            set_hidden(ctx, false);
            repaint_in(ctx, Duration::from_millis(33));
        });
        assert_about(is_back, Duration::from_millis(33));
    }

    #[test]
    fn a_glide_takes_its_time_however_often_it_is_drawn() {
        // the glide times of frames at these moments, each of which asks for the next one at once
        let times = |gap: Duration, moments: &[f64]| -> Vec<f32> {
            let ctx = egui::Context::default();
            let frame = |time: &f64| {
                let mut seconds = 0.0;
                let _ = ctx.run(egui::RawInput { time: Some(*time), ..Default::default() }, |ctx| {
                    set_least_gap(ctx, gap);
                    repaint_in(ctx, Duration::ZERO);
                    seconds = glide_time(ctx);
                    repaint_in(ctx, Duration::ZERO);
                });
                seconds
            };
            moments.iter().map(frame).collect()
        };
        for gap in [0, 33].map(Duration::from_millis) {
            let found = times(gap, &[5.0, 5.01, 5.043, 5.193, 9.0]);
            let wanted = [1.0 / 60.0, 0.01, 0.033, 0.15, 0.2];
            assert!(found.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-4), "{found:?} with {gap:?}");
        }
    }

    #[test]
    fn a_glide_starts_with_one_short_step_whatever_wakes_the_window() {
        for is_woken in [false, true] {
            let ctx = egui::Context::default();
            // the first frame of the app, a rest, and a window that was hidden for a while
            for (time, hidden) in [(5.0, false), (5.5, false), (6.0, false), (6.5, true), (7.0, true), (60.0, false)] {
                if is_woken {
                    ctx.request_repaint();
                }
                let mut seconds = 0.0;
                let _ = ctx.run(egui::RawInput { time: Some(time), ..Default::default() }, |ctx| {
                    set_hidden(ctx, hidden);
                    repaint_in(ctx, Duration::from_millis(500));
                    seconds = glide_time(ctx);
                });
                assert_eq!(seconds, 1.0 / 60.0, "at {time}, woken {is_woken}");
            }
        }
    }

    #[test]
    fn a_spinner_stands_still_in_a_hidden_window() {
        let turning = |hidden| {
            delay_after(|ctx| {
                set_hidden(ctx, hidden);
                egui::CentralPanel::default().show(ctx, spinner);
            })
        };
        assert_eq!((turning(false), turning(true)), (Duration::ZERO, Duration::MAX));
    }
}

#[cfg(test)]
mod theme_tests {
    use super::*;
    use crate::theme::{set_look, Look, Song};
    use crate::theme::color::DEFAULT_ACCENT;

    #[test]
    fn a_wheel_notch_scrolls_by_the_setting_and_turns_controls_as_before() {
        let ctx = egui::Context::default();
        ctx.options_mut(|o| o.line_scroll_speed = crate::config::wheel_step(3.0));
        let notch = egui::RawInput {
            events: vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, -1.0), modifiers: egui::Modifiers::NONE }],
            ..Default::default()
        };
        let mut scrolled = 0.0;
        let _ = ctx.run(notch, |ctx| scrolled = ctx.input(|i| i.raw_scroll_delta.y));
        assert!((scrolled + 120.0).abs() < 1e-3, "{scrolled}");
        assert!((wheel_turn(&ctx, scrolled) + 40.0).abs() < 1e-3);
    }

    #[test]
    fn every_face_has_the_icons() {
        let ctx = egui::Context::default();
        setup_fonts(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            for family in [FontFamily::Proportional, strong_family(), display_family()] {
                let font = FontId::new(14.0, family);
                assert!(ctx.fonts(|f| f.has_glyphs(&font, icons::PLAY) && f.has_glyphs(&font, "Aä")), "{font:?}");
            }
        });
    }

    #[test]
    fn headings_use_the_display_font() {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        assert_eq!(ctx.style().text_styles[&TextStyle::Heading].family, display_family());
    }

    fn drawn(look: Look, add: impl Fn(&mut Ui)) -> Vec<egui::Shape> {
        fn flatten(shape: egui::Shape, out: &mut Vec<egui::Shape>) {
            match shape {
                egui::Shape::Vec(shapes) => shapes.into_iter().for_each(|s| flatten(s, out)),
                shape => out.push(shape),
            }
        }
        set_look(look);
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let input = || egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 900.0))), ..Default::default() };
        let mut out = Vec::new();
        for _ in 0..2 {
            out.clear();
            let frame = ctx.run(input(), |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| add(ui));
            });
            frame.shapes.into_iter().for_each(|s| flatten(s.shape, &mut out));
        }
        out
    }

    #[test]
    fn a_square_look_without_borders_reaches_every_control() {
        let square = Look { radius: 0.0, border: 0.0, ..Look::glass(Song::default()) };
        type Control = (&'static str, fn(&mut Ui));
        let controls: [Control; 13] = [
            ("play button", |ui| drop(play_button(ui, false))),
            ("disc", |ui| disc(ui.painter(), egui::pos2(50.0, 50.0), 20.0, Color32::RED)),
            ("text field", |ui| drop(glass_input(ui, egui::Id::new("a"), &mut String::new(), "hint", 200.0, 1, 14.0))),
            ("action button", |ui| drop(action_button(ui, icons::PLAY, "Play", false))),
            ("glass button", |ui| drop(glass_button(ui, icons::PLAY, "Play"))),
            ("egui's button", |ui| drop(ui.button("Play"))),
            ("switch", |ui| drop(switch(ui, &mut false))),
            ("segments", |ui| {
                segmented(ui, egui::Id::new("b"), &["a", "b"], 0);
            }),
            ("chip", |ui| drop(pill(ui, "chip", true, 60.0))),
            ("navigation", |ui| drop(nav_item(ui, icons::PLAY, "Play", true, Some("1")))),
            ("slider", |ui| drop(thin_slider(ui, &mut 0.5, 100.0))),
            ("progress", |ui| drop(ui.add(progress(0.5)))),
            ("card", |ui| drop(card().show(ui, |ui| ui.label("x")))),
        ];
        let mut wrong = Vec::new();
        for (name, add) in controls {
            for shape in drawn(square, add) {
                match shape {
                    egui::Shape::Rect(r) if r.corner_radius != egui::CornerRadius::ZERO || !r.stroke.is_empty() => {
                        wrong.push((name, format!("{r:?}")));
                    }
                    egui::Shape::Circle(c) => wrong.push((name, format!("{c:?}"))),
                    _ => {}
                }
            }
        }
        let handle = visuals(square).handle_shape;
        set_look(Look::glass(Song::default()));
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert!(matches!(handle, egui::style::HandleShape::Rect { .. }));
        assert_eq!(visuals(Look::glass(Song::default())).handle_shape, egui::style::HandleShape::Circle);
    }

    #[test]
    fn controls_on_paper_are_not_lighter_than_the_paper() {
        use crate::theme::color::Duo;
        let paper = Duo { dark: Color32::from_rgb(243, 238, 226), mid: Color32::from_rgb(184, 50, 26), light: Color32::from_rgb(23, 21, 15) };
        let shape = crate::theme::parts::Shape { radius: 0.0, gap: 0.0, border: 2.0 };
        let look = Look { accent: paper.mid, ..Look::duo(paper, &Vec::new(), &shape) };
        let colors = |add: fn(&mut Ui)| {
            let shapes = drawn(look, add);
            shapes.into_iter().filter_map(|s| match s {
                egui::Shape::Rect(r) => Some([r.fill, r.stroke.color]),
                _ => None,
            }).flatten().filter(|c| *c != Color32::TRANSPARENT).map(|c| paper.dark.blend(c)).collect::<Vec<_>>()
        };
        let mut wrong = Vec::new();
        for (name, add) in [
            ("button", (|ui| drop(glass_button(ui, icons::PLAY, "Play"))) as fn(&mut Ui)),
            ("field", |ui| drop(glass_input(ui, egui::Id::new("a"), &mut String::new(), "hint", 200.0, 1, 14.0))),
            ("disabled switch", |ui| {
                apply_visuals(ui.ctx());
                ui.set_style(ui.ctx().style());
                ui.disable();
                switch(ui, &mut false);
            }),
        ] {
            let seen = colors(add);
            assert!(!seen.is_empty());
            // egui rounds when it fades, by 2 of 255 here.
            wrong.extend(seen.into_iter().filter(|c| luminance(*c) > luminance(paper.dark) + 0.01).map(|c| (name, c)));
        }
        // Its track, its edge, its knob
        let edge = colors(|ui| drop(switch(ui, &mut false)))[1];
        set_look(Look::glass(Song::default()));
        assert!(wrong.is_empty(), "{wrong:?}");
        assert_eq!(edge, paper.dark.blend(look.edge), "the switch has the edge of the other controls");
    }

    #[test]
    fn the_play_icon_is_readable_when_text_on_the_accent_is_light() {
        let look = Look { on_accent: Color32::WHITE, ..Look::glass(Song::default()) };
        let shapes = drawn(look, |ui| drop(play_button(ui, false)));
        set_look(Look::glass(Song::default()));
        let ink = shapes.iter().find_map(|s| match s {
            egui::Shape::Text(t) => Some(t.galley.job.sections[0].format.color),
            _ => None,
        });
        assert_eq!(ink, Some(look.background));
    }

    #[test]
    fn the_look_follows_the_song() {
        set_look(Look::glass(Song { accent: Color32::RED, ..Default::default() }));
        assert_eq!(look().accent, Color32::RED);
        set_look(Look::glass(Song::default()));
        assert_eq!(look().accent, DEFAULT_ACCENT);
    }

    #[test]
    fn open_menus_are_outlined_in_the_menu_edge() {
        set_look(Look { menu_edge: Color32::RED, ..Look::glass(Song::default()) });
        let ctx = egui::Context::default();
        apply_visuals(&ctx);
        set_look(Look::glass(Song::default()));
        assert_eq!(ctx.style().visuals.widgets.open.bg_stroke, Stroke::new(1.0_f32, Color32::RED));
    }

    // egui has `Style::debug` only there.
    #[cfg(debug_assertions)]
    #[test]
    fn a_spinner_says_what_it_is() {
        let ctx = egui::Context::default();
        ctx.style_mut(|style| style.debug.show_interactive_widgets = true);
        let mut own = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| own = Some(spinner(ui).id));
        });
        let kind = ctx.viewport(|viewport| viewport.prev_pass.widgets.info(own.unwrap()).map(|info| info.typ));
        assert_eq!(kind, Some(egui::WidgetType::ProgressIndicator));
    }

    #[test]
    fn progress_bars_keep_todays_shape() {
        let radius = |look: Look| {
            let shapes = drawn(look, |ui| drop(ui.add(progress(0.5))));
            shapes.iter().find_map(|s| match s {
                egui::Shape::Rect(r) if r.corner_radius != egui::CornerRadius::ZERO => Some(r.corner_radius),
                _ => None,
            })
        };
        assert_eq!(radius(Look::glass(Song::default())), Some(egui::CornerRadius::same(15)));
    }

    #[test]
    fn a_glide_starts_from_where_it_is_and_takes_its_time() {
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let mut g = Glide::new(0.0_f32);
        assert_eq!(g.at(10.0, 0.0, 2.0, 0.0, lerp), 0.0);
        // a new goal: nothing happens at once, then it moves smoothly, and it ends on the goal
        assert_eq!(g.at(10.0, 1.0, 2.0, 0.0, lerp), 0.0);
        let mid = g.at(11.0, 1.0, 2.0, 0.0, lerp);
        assert!((mid - 0.5).abs() < 1e-5, "{mid}");
        assert!(!g.done(11.0));
        assert_eq!(g.at(12.5, 1.0, 2.0, 0.0, lerp), 1.0);
        assert!(g.done(12.5));
        // a goal that changes midway starts from the value reached so far, not from the old start
        let mut g = Glide::new(0.0_f32);
        g.at(0.0, 1.0, 2.0, 0.0, lerp);
        let reached = g.at(1.0, 1.0, 2.0, 0.0, lerp);
        let after = g.at(1.0, 0.0, 2.0, 0.0, lerp);
        assert!((after - reached).abs() < 1e-5, "no jump: {reached} -> {after}");
        // a head start shortens the wait (the song changed before the colours were known)
        let mut g = Glide::new(0.0_f32);
        g.at(5.0, 1.0, 4.0, 2.0, lerp);
        assert!((g.at(5.0, 1.0, 4.0, 2.0, lerp) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn a_settled_glide_is_at_its_goal_on_every_clock() {
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        for (goal, later) in [(1.0, 1.0), (3.0, 3.0)] {
            let mut g = Glide::new(0.0_f32);
            g.at(100.0, 1.0, 2.0, 0.0, lerp);
            g.settle();
            assert_eq!(g.at(0.0, goal, 2.0, 0.0, lerp), later);
            // from then on it glides again
            assert_eq!(g.at(1.0, 5.0, 2.0, 0.0, lerp), later);
            assert_eq!(g.at(2.0, 5.0, 2.0, 0.0, lerp), (later + 5.0) / 2.0);
        }
    }
}
