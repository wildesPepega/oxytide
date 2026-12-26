//! Draws the covers as fields of blocks. Each goes into a target with depth of its own first, because the
//! window has neither depth nor smooth edges.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eframe::egui;
use eframe::egui_glow;
use eframe::glow::{self, HasContext};

use crate::cover3d::{compile, shader_header};
use crate::flood_gl::{check, delete, let_go, texture, window, Made};
use crate::pulse::BANDS;
use crate::relief::{self, share, target, Cover, Rung, CAMERA, HEIGHT, MOST_PIXELS, RINGS};

pub use crate::flood_gl::State;

/// Belongs to one window.
#[derive(Default)]
pub struct Painter(Arc<Mutex<Shared>>);

#[derive(Default)]
struct Shared {
    state: State,
    gpu: Option<Gpu>,
    has_failed: bool,
    /// What the log has already.
    said: Vec<String>,
}

pub struct Frame {
    /// The last one lies on top.
    pub covers: Vec<(Cover, egui::TextureId)>,
    pub rings: [f32; RINGS],
    pub bands: [f32; BANDS],
    pub rung: Rung,
    /// In seconds.
    pub time: f64,
    pub opacity: f32,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Painter {
    /// `Failed`: the shaders do not compile.
    pub fn state(&self) -> State {
        lock(&self.0).state
    }

    /// Whether a target was incomplete or OpenGL reported an error since the last call.
    pub fn take_failure(&self) -> bool {
        std::mem::take(&mut lock(&self.0).has_failed)
    }

    #[cfg(test)]
    pub fn set_state(&self, state: State) {
        lock(&self.0).state = state;
    }

    #[cfg(test)]
    pub fn fail_target(&self) {
        lock(&self.0).has_failed = true;
    }

    /// As if the graphics card had a target.
    #[cfg(test)]
    pub fn hold_target(&self) {
        lock(&self.0).gpu = Some(tests::gpu());
    }

    #[cfg(test)]
    pub fn drop_target(&self) {
        lock(&self.0).gpu = None;
    }

    /// Compiles the shaders in a paint callback without drawing.
    pub fn prepare(&self, painter: &egui::Painter) {
        if self.state() == State::Untried {
            self.draw_on(painter, painter.ctx().screen_rect(), |shared, painter, _| shared.prepare(painter.gl()));
        }
    }

    /// The covers stand where they say, and only the clip rectangle of `painter` cuts them. `area` is what
    /// egui takes as the place of all of them.
    pub fn paint(&self, painter: &egui::Painter, area: egui::Rect, frame: Frame) {
        self.draw_on(painter, area, move |shared, painter, info| shared.draw(painter, info, &frame));
    }

    /// Deletes the target; the program stays.
    pub fn free(&self, painter: &egui::Painter) {
        if lock(&self.0).gpu.as_ref().is_none_or(|gpu| gpu.target.is_none()) {
            return;
        }
        self.draw_on(painter, painter.ctx().screen_rect(), |shared, painter, _| {
            if let Some(gpu) = &mut shared.gpu {
                // SAFETY: as in `Shared::try_draw`.
                unsafe { gpu.forget_target(painter.gl()) };
            }
        });
    }

    fn draw_on(&self, painter: &egui::Painter, rect: egui::Rect, draw: impl Fn(&mut Shared, &egui_glow::Painter, &egui::PaintCallbackInfo) + Send + Sync + 'static) {
        let shared = self.0.clone();
        let ctx = painter.ctx().clone();
        let callback = move |info: egui::PaintCallbackInfo, painter: &egui_glow::Painter| {
            let mut shared = lock(&shared);
            let before = (shared.state, shared.has_failed);
            draw(&mut shared, painter, &info);
            // the app arranges the next frame without what has failed
            if before != (shared.state, shared.has_failed) && (shared.state == State::Failed || shared.has_failed) {
                ctx.request_repaint();
            }
        };
        painter.add(egui::PaintCallback { rect, callback: Arc::new(egui_glow::CallbackFn::new(callback)) });
    }
}

/// In pixels. A cover that reaches further is nonsense, and its numbers can overflow on the card.
const FURTHEST: f32 = 1e6;

/// The left, bottom, width and height in the window's pixels of what is seen of a cover.
fn place(cover: &Cover, info: &egui::PaintCallbackInfo) -> Option<[i32; 4]> {
    let values = [cover.center.x, cover.center.y, cover.size, cover.tilt, cover.pitch, cover.yaw, cover.rise];
    if cover.size <= 0.0 || !values.iter().all(|value| value.is_finite()) {
        return None;
    }
    let bounds = cover.bounds() * info.pixels_per_point;
    if [bounds.left(), bounds.right(), bounds.top(), bounds.bottom()].iter().any(|side| side.abs() > FURTHEST) {
        return None;
    }
    let clip = info.clip_rect_in_pixels();
    // a pixel more, for the smooth edge
    let left = (bounds.left().floor() as i32).saturating_sub(1).max(clip.left_px);
    let right = (bounds.right().ceil() as i32).saturating_add(1).min(clip.left_px + clip.width_px);
    let top = (bounds.top().floor() as i32).saturating_sub(1).max(clip.top_px);
    let bottom = (bounds.bottom().ceil() as i32).saturating_add(1).min(clip.top_px + clip.height_px);
    let height = window(info)[1];
    (left < right && top < bottom).then(|| [left, height - bottom, right - left, bottom - top])
}

fn pixels([width, height]: [u32; 2]) -> u64 {
    u64::from(width) * u64::from(height)
}

/// How much smaller than the limit asks for a cover may be drawn, so that its target can stay.
const SOFTEST: f32 = 0.9;

/// How long, in seconds, the covers have to take up about the same room before a target that is far too
/// large goes, and how many pixels are about the same. At a song change or a pause the covers shrink and
/// grow again within a second.
const REST: f64 = 1.0;
const SAME: u32 = 32;

#[derive(Clone, Copy, Default)]
struct Rest {
    seen: [u32; 2],
    since: f64,
}

impl Rest {
    fn has_come(&mut self, seen: [u32; 2], now: f64) -> bool {
        if (0..2).any(|side| self.seen[side].abs_diff(seen[side]) > SAME) || now < self.since {
            *self = Self { seen, since: now };
        }
        now - self.since >= REST
    }
}

/// How large the target is for covers that take up `seen`, and how much smaller they are drawn. A cover
/// that glides or turns takes up another size in every frame, so there is some room, and a target that is
/// `there` stays if it is not far too large, or as long as the covers have not rested. Where [`MOST_PIXELS`]
/// leaves no room, the covers are fitted into the one that is there.
fn room(there: [u32; 2], seen: [u32; 2], has_rested: bool) -> ([u32; 2], f32) {
    let (wanted, least) = target(seen);
    let limit = u64::from(MOST_PIXELS);
    let most = if has_rested { (3 * pixels(wanted) + (1 << 16)).min(limit) } else { limit };
    let fits = |size: &[u32; 2]| size[0] >= wanted[0] && size[1] >= wanted[1] && pixels(*size) <= most;
    let round = wanted.map(|side| side.next_multiple_of(64));
    let both = [round[0].max(there[0]), round[1].max(there[1])];
    // a cover that has begun to grow will go on
    let more = [0, 1].map(|side| both[side].max((there[side] * 27 / 20).next_multiple_of(64)));
    let more = if pixels(more) > limit {
        let by = (limit as f64 / pixels(both) as f64).sqrt().max(1.0);
        both.map(|side| (f64::from(side) * by) as u32)
    } else {
        more
    };
    let shrink = |size: [u32; 2]| (size[0] as f32 / seen[0] as f32).min(size[1] as f32 / seen[1] as f32).min(1.0);
    let can_stay = pixels(both) > limit && pixels(there) <= most && shrink(there) >= SOFTEST * least;
    let size = if can_stay { there } else { [there, more, both, round].into_iter().find(fits).unwrap_or(wanted) };
    (size, shrink(size))
}

struct Placed<'a> {
    cover: &'a Cover,
    texture: glow::Texture,
    place: [i32; 4],
}

impl Shared {
    fn say(&mut self, why: String) {
        if !self.said.contains(&why) {
            log::warn!("could not draw the relief: {why}");
            self.said.push(why);
        }
    }

    fn prepare(&mut self, gl: &glow::Context) {
        if self.state != State::Untried {
            return;
        }
        // an error from before is not one of the relief
        let _ = check(gl);
        let made = Gpu::new(gl);
        // SAFETY: as in `try_draw`.
        unsafe { let_go(gl) };
        match made {
            Ok(gpu) => {
                self.gpu = Some(gpu);
                self.state = State::Works;
            }
            Err(why) => {
                self.say(why);
                self.state = State::Failed;
            }
        }
    }

    fn draw(&mut self, painter: &egui_glow::Painter, info: &egui::PaintCallbackInfo, frame: &Frame) {
        let covers: Vec<Placed> = frame
            .covers
            .iter()
            .filter_map(|(cover, texture)| Some(Placed { cover, place: place(cover, info)?, texture: painter.texture(*texture)? }))
            .collect();
        let gl = painter.gl();
        self.prepare(gl);
        if covers.is_empty() {
            return;
        }
        let Some(gpu) = &mut self.gpu else { return };
        if let Err(why) = gpu.try_draw(gl, info, frame, &covers) {
            // the target can be what failed
            // SAFETY: as in `try_draw`.
            unsafe { gpu.forget_target(gl) };
            self.say(why);
            self.has_failed = true;
        }
    }
}

struct Target {
    made: Vec<Made>,
    size: [u32; 2],
    samples: i32,
    /// With depth. The same as `flat` without multisampling.
    drawn: glow::Framebuffer,
    flat: glow::Framebuffer,
    picture: glow::Texture,
}

impl Target {
    fn new(gl: &glow::Context, size: [u32; 2], samples: i32) -> Result<Self, String> {
        let mut made = Vec::new();
        match Self::make(gl, size, samples, &mut made) {
            Ok(target) => Ok(Self { made, ..target }),
            Err(why) => {
                // SAFETY: as in `Gpu::try_draw`.
                unsafe { delete(gl, made) };
                Err(why)
            }
        }
    }

    fn make(gl: &glow::Context, size: [u32; 2], samples: i32, made: &mut Vec<Made>) -> Result<Self, String> {
        let [width, height] = size.map(|side| side as i32);
        // SAFETY: as in `Gpu::try_draw`.
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            let picture = texture(gl)?;
            made.push(Made::Texture(picture));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, width, height, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            // a cover that is drawn smaller is stretched
            for filter in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, filter, glow::LINEAR as i32);
            }
            let mut framebuffer = || {
                let framebuffer = gl.create_framebuffer()?;
                made.push(Made::Frame(framebuffer));
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                Ok::<_, String>(framebuffer)
            };
            let flat = framebuffer()?;
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(picture), 0);
            let mut drawn = flat;
            let mut attachments = vec![(glow::DEPTH_ATTACHMENT, glow::DEPTH_COMPONENT24)];
            if samples > 0 {
                complete(gl)?;
                drawn = framebuffer()?;
                attachments.push((glow::COLOR_ATTACHMENT0, glow::RGBA8));
            }
            for (attachment, format) in attachments {
                let pixels = gl.create_renderbuffer()?;
                made.push(Made::Pixels(pixels));
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(pixels));
                gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, samples, format, width, height);
                gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, attachment, glow::RENDERBUFFER, Some(pixels));
            }
            complete(gl)?;
            Ok(Self { made: Vec::new(), size, samples, drawn, flat, picture })
        }
    }
}

unsafe fn complete(gl: &glow::Context) -> Result<(), String> {
    // a card that refuses the storage also calls the target incomplete, which does not tell why
    check(gl).map_err(|why| format!("no target: {why}"))?;
    match unsafe { gl.check_framebuffer_status(glow::FRAMEBUFFER) } {
        glow::FRAMEBUFFER_COMPLETE => Ok(()),
        status => Err(format!("the target is incomplete ({status:#06x})")),
    }
}

/// What drawing into the target changes. egui does not bind the framebuffers again after a callback.
struct Outside {
    drawn: Option<glow::Framebuffer>,
    read: Option<glow::Framebuffer>,
    is_clipped: bool,
}

impl Outside {
    unsafe fn new(gl: &glow::Context) -> Self {
        unsafe {
            Self {
                drawn: gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING),
                read: gl.get_parameter_framebuffer(glow::READ_FRAMEBUFFER_BINDING),
                is_clipped: gl.is_enabled(glow::SCISSOR_TEST),
            }
        }
    }

    /// Back to the window, blended as egui blends.
    unsafe fn enter(&self, gl: &glow::Context) {
        unsafe {
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, self.drawn);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, self.read);
            if self.is_clipped {
                gl.enable(glow::SCISSOR_TEST);
            }
            gl.disable(glow::DEPTH_TEST);
            gl.enable(glow::BLEND);
        }
    }
}

struct Gpu {
    blocks: glow::Program,
    show: glow::Program,
    vertices: glow::VertexArray,
    target: Option<Target>,
    rest: Rest,
}

/// The corners of a block and its sides: 0 the top, 1 left and right, 2 front and back. The bottom is
/// never seen.
fn block() -> Vec<f32> {
    let sides: [(f32, [[u8; 3]; 4]); 5] = [
        (0.0, [[0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1]]),
        (1.0, [[0, 0, 0], [0, 1, 0], [0, 1, 1], [0, 0, 1]]),
        (1.0, [[1, 0, 0], [1, 1, 0], [1, 1, 1], [1, 0, 1]]),
        (2.0, [[0, 0, 0], [1, 0, 0], [1, 0, 1], [0, 0, 1]]),
        (2.0, [[0, 1, 0], [1, 1, 0], [1, 1, 1], [0, 1, 1]]),
    ];
    let mut vertices = Vec::new();
    for (side, corners) in sides {
        for corner in [0, 1, 2, 0, 2, 3] {
            vertices.extend(corners[corner].map(f32::from));
            vertices.push(side);
        }
    }
    vertices
}

impl Gpu {
    fn new(gl: &glow::Context) -> Result<Self, String> {
        let mut made = Vec::new();
        match Self::make(gl, &mut made) {
            Ok(gpu) => Ok(gpu),
            Err(why) => {
                // SAFETY: as in `try_draw`.
                unsafe {
                    let_go(gl);
                    delete(gl, made);
                }
                Err(why)
            }
        }
    }

    fn make(gl: &glow::Context, made: &mut Vec<Made>) -> Result<Self, String> {
        let header = shader_header(gl)?;
        // egui decides the same way whether a texture gives linear values
        let is_linear = gl.version().is_embedded || gl.supported_extensions().iter().any(|name| name.contains("sRGB"));
        let [rest, bass, own] = HEIGHT;
        let numbers = format!("const float REST = {rest:?}, BASS = {bass:?}, OWN = {own:?}, CAMERA = {CAMERA:?};\nconst int RINGS = {RINGS}, BANDS = {BANDS};\n");
        // SAFETY: as in `try_draw`.
        unsafe {
            let mut program = |vertex: &str, fragment: &str| {
                let program = compile(gl, header, vertex, fragment)?;
                made.push(Made::Program(program));
                Ok::<_, String>(program)
            };
            let blocks = program(&format!("{numbers}{GAMMA}{BLOCKS}"), &format!("{GAMMA}{COLOR}"))?;
            let show = program(QUAD, SHOW)?;
            gl.use_program(Some(blocks));
            gl.uniform_1_i32(gl.get_uniform_location(blocks, "u_cover").as_ref(), 0);
            gl.uniform_1_i32(gl.get_uniform_location(blocks, "u_is_linear").as_ref(), i32::from(is_linear));
            gl.use_program(Some(show));
            gl.uniform_1_i32(gl.get_uniform_location(show, "u_picture").as_ref(), 0);

            let vertices = gl.create_vertex_array()?;
            made.push(Made::Vertices(vertices));
            let points = gl.create_buffer()?;
            made.push(Made::Points(points));
            gl.bind_vertex_array(Some(vertices));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(points));
            let corners: Vec<u8> = block().into_iter().flat_map(f32::to_ne_bytes).collect();
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &corners, glow::STATIC_DRAW);
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 4, glow::FLOAT, false, 0, 0);
            check(gl)?;
            Ok(Self { blocks, show, vertices, target: None, rest: Rest::default() })
        }
    }

    unsafe fn forget_target(&mut self, gl: &glow::Context) {
        if let Some(target) = self.target.take() {
            unsafe { delete(gl, target.made) };
        }
    }

    fn try_draw(&mut self, gl: &glow::Context, info: &egui::PaintCallbackInfo, frame: &Frame, covers: &[Placed]) -> Result<(), String> {
        let _ = check(gl);
        // SAFETY: egui calls this with its context current, and the objects are from this context.
        unsafe {
            let outside = Outside::new(gl);
            let drawn = self.draw(gl, info, frame, covers, &outside);
            outside.enter(gl);
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);
            let_go(gl);
            let egui = info.viewport_in_pixels();
            gl.viewport(egui.left_px, egui.from_bottom_px, egui.width_px, egui.height_px);
            let rest = check(gl);
            drawn.and(rest)
        }
    }

    unsafe fn draw(&mut self, gl: &glow::Context, info: &egui::PaintCallbackInfo, frame: &Frame, covers: &[Placed], outside: &Outside) -> Result<(), String> {
        let largest = covers.iter().fold([0, 0], |[width, height], placed| {
            let [_, _, w, h] = placed.place;
            [w.unsigned_abs().max(width), h.unsigned_abs().max(height)]
        });
        unsafe {
            let shrink = self.make_room(gl, largest, frame)?;
            let Some(target) = &self.target else { return Ok(()) };
            gl.use_program(Some(self.blocks));
            gl.uniform_1_f32_slice(gl.get_uniform_location(self.blocks, "u_rings[0]").as_ref(), &frame.rings.map(share));
            gl.uniform_1_f32_slice(gl.get_uniform_location(self.blocks, "u_bands[0]").as_ref(), &frame.bands.map(share));
            gl.bind_vertex_array(Some(self.vertices));
            for placed in covers {
                let [_, _, width, height] = placed.place;
                let small = |side: i32, most: u32| ((side as f32 * shrink).round() as i32).clamp(1, most as i32);
                let size = [small(width, target.size[0]), small(height, target.size[1])];
                self.fill(gl, info, placed, target, size);
                outside.enter(gl);
                check(gl)?;
                self.show(gl, placed.place, target, size, frame.opacity);
            }
        }
        Ok(())
    }

    /// Answers how much smaller the covers have to be drawn.
    unsafe fn make_room(&mut self, gl: &glow::Context, seen: [u32; 2], frame: &Frame) -> Result<f32, String> {
        let samples = frame.rung.samples();
        let there = self.target.as_ref().filter(|target| target.samples == samples).map_or([0, 0], |target| target.size);
        let (size, shrink) = room(there, seen, self.rest.has_come(seen, frame.time));
        if size != there {
            unsafe { self.forget_target(gl) };
            self.target = Some(Target::new(gl, size, samples)?);
        }
        Ok(shrink)
    }

    /// Draws a cover into the corner of the target.
    unsafe fn fill(&self, gl: &glow::Context, info: &egui::PaintCallbackInfo, placed: &Placed, target: &Target, [width, height]: [i32; 2]) {
        let Placed { cover, texture, place } = placed;
        let [left, bottom, seen_width, seen_height] = place.map(|side| side as f32);
        let scale = cover.scale() * info.pixels_per_point;
        let center = cover.center * info.pixels_per_point;
        let from_bottom = info.screen_size_px[1] as f32 - center.y;
        let side = cover.blocks.clamp(1, relief::BLOCKS) as i32;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target.drawn));
            gl.viewport(0, 0, width, height);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.enable(glow::DEPTH_TEST);
            gl.clear_buffer_f32_slice(glow::COLOR, 0, &[0.0; 4]);
            gl.clear_buffer_f32_slice(glow::DEPTH, 0, &[1.0]);

            gl.use_program(Some(self.blocks));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(*texture));
            let at = |name| gl.get_uniform_location(self.blocks, name);
            gl.uniform_1_i32(at("u_side").as_ref(), side);
            gl.uniform_1_f32(at("u_rise").as_ref(), share(cover.rise));
            gl.uniform_2_f32(at("u_yaw").as_ref(), cover.yaw.cos(), cover.yaw.sin());
            gl.uniform_2_f32(at("u_pitch").as_ref(), cover.pitch.cos(), cover.pitch.sin());
            gl.uniform_2_f32(at("u_zoom").as_ref(), 2.0 * scale / seen_width, 2.0 * scale / seen_height);
            let middle = |center: f32, from: f32, length: f32| (center - from) * 2.0 / length - 1.0;
            gl.uniform_2_f32(at("u_middle").as_ref(), middle(center.x, left, seen_width), middle(from_bottom, bottom, seen_height));
            gl.draw_arrays_instanced(glow::TRIANGLES, 0, 30, side * side);

            if target.drawn != target.flat {
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(target.flat));
                gl.blit_framebuffer(0, 0, width, height, 0, 0, width, height, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            }
        }
    }

    /// Draws what [`Self::fill`] has left there into the window.
    unsafe fn show(&self, gl: &glow::Context, [left, bottom, seen_width, seen_height]: [i32; 4], target: &Target, size: [i32; 2], opacity: f32) {
        unsafe {
            gl.viewport(left, bottom, seen_width, seen_height);
            gl.use_program(Some(self.show));
            gl.bind_texture(glow::TEXTURE_2D, Some(target.picture));
            gl.uniform_2_f32(gl.get_uniform_location(self.show, "u_drawn").as_ref(), size[0] as f32, size[1] as f32);
            gl.uniform_1_f32(gl.get_uniform_location(self.show, "u_opacity").as_ref(), opacity);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
    }
}

const GAMMA: &str = "
uniform bool u_is_linear;
uniform sampler2D u_cover;
vec3 color_of(vec4 texel) {
    vec3 c = texel.rgb;
    return u_is_linear ? mix(c * 12.92, 1.055 * pow(max(c, 0.0), vec3(1.0 / 2.4)) - 0.055, step(0.0031308, c)) : c;
}
";

const BLOCKS: &str = "
layout(location = 0) in vec4 a_corner;
uniform int u_side;
uniform float u_rise;
// each the cosine and the sine
uniform vec2 u_yaw;
uniform vec2 u_pitch;
uniform vec2 u_zoom;
uniform vec2 u_middle;
uniform float u_rings[RINGS];
uniform float u_bands[BANDS];
out vec3 v_block;
out vec2 v_place;
out float v_shade;
void main() {
    vec2 block = vec2(gl_InstanceID % u_side, gl_InstanceID / u_side);
    vec2 middle = (block + 0.5) / float(u_side);
    vec3 color = color_of(textureLod(u_cover, middle, 0.0));
    float light = clamp(dot(color, vec3(0.3, 0.59, 0.11)), 0.0, 1.0);
    float ring = u_rings[int(length(middle - 0.5) * 1.414 * 46.0)];
    float band = u_bands[min(int(light * float(BANDS)), BANDS - 1)];
    float height = u_rise * (REST + BASS * ring * (0.3 + light) + OWN * band * light);

    vec2 p = (block + 0.5 + (a_corner.xy - 0.5) * mix(1.0, 0.9, u_rise)) / float(u_side) * 2.0 - 1.0;
    p = vec2(p.x * u_yaw.x + p.y * u_yaw.y, p.x * u_yaw.y - p.y * u_yaw.x);
    float z = a_corner.z * height;
    float up = p.y * u_pitch.x + z * u_pitch.y;
    float away = CAMERA + p.y * u_pitch.y - z * u_pitch.x;
    // from 0.5 to 10 in front of the eye
    gl_Position = vec4(vec2(p.x, up) * u_zoom + u_middle * away, (away * 8.4 - 8.0) / 7.6, away);

    v_shade = a_corner.w < 0.5 ? 1.0 + height * 0.9 : (a_corner.w < 1.5 ? 0.62 : 0.4);
    v_block = color * v_shade;
    v_place = (block + a_corner.xy) / float(u_side);
}
";

const COLOR: &str = "
uniform float u_rise;
in vec3 v_block;
in vec2 v_place;
in float v_shade;
out vec4 o_color;
void main() {
    vec3 cover = color_of(texture(u_cover, v_place)) * v_shade;
    o_color = vec4(mix(cover, v_block, smoothstep(0.0, 0.25, u_rise)), 1.0);
}
";

const QUAD: &str = "
out vec2 v_place;
void main() {
    v_place = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    gl_Position = vec4(v_place * 2.0 - 1.0, 0.0, 1.0);
}
";

const SHOW: &str = "
uniform sampler2D u_picture;
uniform vec2 u_drawn;
uniform float u_opacity;
in vec2 v_place;
out vec4 o_color;
void main() {
    vec2 place = clamp(v_place * u_drawn, vec2(0.5), u_drawn - 0.5);
    o_color = texture(u_picture, place / vec2(textureSize(u_picture, 0))) * u_opacity;
}
";

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;
    use crate::app::covers_of_a_glide;
    use crate::relief::{cover, Scene};
    use eframe::egui::{Pos2, Rect, Vec2};

    /// Something is in the graphics card, with a target.
    pub fn gpu() -> Gpu {
        let name = NonZeroU32::MIN;
        let program = glow::NativeProgram(name);
        let frame = glow::NativeFramebuffer(name);
        let target = Target { made: Vec::new(), size: [64, 64], samples: 4, drawn: frame, flat: frame, picture: glow::NativeTexture(name) };
        Gpu { blocks: program, show: program, vertices: glow::NativeVertexArray(name), target: Some(target), rest: Rest::default() }
    }

    #[test]
    fn a_new_painter_is_untried() {
        let painter = Painter::default();
        assert_eq!(painter.state(), State::Untried);
        assert!(!painter.take_failure());
    }

    #[test]
    fn a_failure_is_told_once() {
        let painter = Painter::default();
        painter.fail_target();
        assert!(painter.take_failure());
        assert!(!painter.take_failure());
    }

    fn info(clip_rect: Rect) -> egui::PaintCallbackInfo {
        let viewport = Rect::from_min_size(Pos2::ZERO, Vec2::new(1440.0, 900.0));
        egui::PaintCallbackInfo { viewport, clip_rect, pixels_per_point: 1.25, screen_size_px: [1800, 1125] }
    }

    fn flat() -> Cover {
        let scene = Scene { window: Vec2::new(1440.0, 900.0), area: egui::Rangef::new(0.0, 900.0), focus: 0.0, closeness: 1.0, far: 0.0, mouse: Vec2::ZERO, time: 0.0 };
        cover(&scene, 0.0, 0.0, None, Rung::Fine)
    }

    #[test]
    fn a_cover_is_drawn_only_where_it_is_seen() {
        let everything = Rect::from_min_size(Pos2::ZERO, Vec2::new(1440.0, 900.0));
        // 430.92 points around 720 and 328.5
        assert_eq!(place(&flat(), &info(everything)), Some([629, 444, 542, 541]));
        let half = Rect::from_min_max(Pos2::ZERO, Pos2::new(720.0, 900.0));
        assert_eq!(place(&flat(), &info(half)), Some([629, 444, 271, 541]));
        for gone in [Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 900.0)), Rect::NOTHING] {
            assert_eq!(place(&flat(), &info(gone)), None);
        }
    }

    #[test]
    fn a_cover_without_a_place_is_left_out() {
        let everything = Rect::from_min_size(Pos2::ZERO, Vec2::new(1440.0, 900.0));
        for bad in [f32::NAN, f32::INFINITY] {
            assert_eq!(place(&Cover { center: Pos2::new(bad, 1.0), ..flat() }, &info(everything)), None);
            assert_eq!(place(&Cover { yaw: bad, ..flat() }, &info(everything)), None);
            // the bounds alone do not show this one
            assert_eq!(place(&Cover { rise: bad, ..flat() }, &info(everything)), None);
        }
        assert_eq!(place(&Cover { size: 0.0, ..flat() }, &info(everything)), None);
        assert_eq!(place(&Cover { size: 1e4, ..flat() }, &info(everything)), Some([0, 0, 1800, 1125]));
        for huge in [1e8, 1e38, f32::MAX] {
            assert_eq!(place(&Cover { size: huge, ..flat() }, &info(everything)), None, "{huge}");
            assert_eq!(place(&Cover { size: 1e4, center: Pos2::new(huge, 300.0), ..flat() }, &info(everything)), None, "{huge}");
        }
    }

    #[test]
    fn the_target_is_not_made_anew_for_every_size() {
        let first = room([0, 0], [700, 500], true).0;
        assert_eq!(first, [704, 512]);
        assert_eq!(room(first, [630, 440], true), (first, 1.0));
        assert_eq!(room(first, [100, 80], true), ([128, 128], 1.0));
        assert_eq!(room([0, 0], [1600, 1500], true), ([1600, 1500], 1.0));
        for has_rested in [true, false] {
            assert_eq!(room(first, [720, 500], has_rested), ([960, 704], 1.0));
            assert!(pixels(room([2000, 1200], [1200, 1900], has_rested).0) <= u64::from(MOST_PIXELS));
        }
    }

    #[test]
    fn a_target_that_is_too_large_goes_when_the_covers_have_rested() {
        assert_eq!(room([704, 512], [100, 80], false), ([704, 512], 1.0));
        let mut rest = Rest::default();
        assert!(!rest.has_come([700, 500], 5.0));
        assert!(!rest.has_come([690, 480], 5.9));
        assert!(rest.has_come([690, 480], 6.0));
        assert!(!rest.has_come([600, 480], 6.1) && !rest.has_come([600, 480], 7.0));
        assert!(rest.has_come([600, 480], 7.2));
        assert!(!rest.has_come([600, 480], 1.0), "another clock");
    }

    /// The targets for these covers, one list of them for each frame.
    fn targets_of(window: Vec2, there: &mut [u32; 2], rest: &mut Rest, frames: &[(f64, Vec<Cover>)]) -> usize {
        let clip_rect = Rect::from_min_size(Pos2::ZERO, window);
        let info = egui::PaintCallbackInfo { viewport: clip_rect, clip_rect, pixels_per_point: 1.0, screen_size_px: [window.x as u32, window.y as u32] };
        let mut made = 0;
        for (time, covers) in frames {
            let places: Vec<[i32; 4]> = covers.iter().filter_map(|cover| place(cover, &info)).collect();
            if places.is_empty() {
                continue;
            }
            let side = |side: usize| places.iter().map(|place| place[side].unsigned_abs()).max().unwrap();
            let seen = [side(2), side(3)];
            let (size, shrink) = room(*there, seen, rest.has_come(seen, *time));
            assert!(pixels(size) <= u64::from(MOST_PIXELS) && shrink >= SOFTEST * target(seen).1, "{seen:?} by {shrink} in {size:?}");
            made += usize::from(size != *there);
            *there = size;
        }
        made
    }

    #[test]
    fn a_song_change_or_a_pause_makes_few_targets() {
        // from 2560 × 1600 on, a cover that rises comes near the limit
        for (width, height) in [(1440.0, 900.0), (2560.0, 1440.0), (2560.0, 1600.0), (2880.0, 1800.0), (3000.0, 2000.0), (3840.0, 2160.0)] {
            let window = Vec2::new(width, height);
            let (mut there, mut rest) = ([0, 0], Rest::default());
            let mut counts = Vec::new();
            for (event, frames) in covers_of_a_glide(window) {
                counts.push((event, targets_of(window, &mut there, &mut rest, &frames)));
                if event == "resume" {
                    // the first target is there since the view was opened with a paused song
                    let (mut there, mut rest) = ([0, 0], Rest::default());
                    targets_of(window, &mut there, &mut rest, &frames[..1]);
                    counts.push(("opened while paused, then on", targets_of(window, &mut there, &mut rest, &frames[1..])));
                }
            }
            assert!(counts.iter().all(|(_, made)| *made <= 2), "{window}: {counts:?}");
        }
    }

    /// Draws the current cover in windows of these sizes, one frame after the other, and counts the targets.
    fn targets(windows: impl Iterator<Item = (f32, f32)>, mouse: impl Fn(f32) -> Vec2) -> usize {
        let (mut there, mut rest) = ([0, 0], Rest::default());
        let mut made = 0;
        for (frame, (width, height)) in windows.enumerate() {
            let window = Vec2::new(width, height);
            let time = frame as f32 / 60.0;
            let scene = Scene { window, area: egui::Rangef::new(0.0, height), focus: 0.0, closeness: 1.0, far: 0.0, mouse: mouse(time), time: f64::from(time) };
            let clip_rect = Rect::from_min_size(Pos2::ZERO, window);
            let info = egui::PaintCallbackInfo { viewport: clip_rect, clip_rect, pixels_per_point: 1.0, screen_size_px: [width as u32, height as u32] };
            let [_, _, wide, high] = place(&cover(&scene, 0.0, 1.0, None, Rung::Fine), &info).unwrap();
            let seen = [wide.unsigned_abs(), high.unsigned_abs()];
            let (size, shrink) = room(there, seen, rest.has_come(seen, f64::from(time)));
            assert!(pixels(size) <= u64::from(MOST_PIXELS), "{size:?}");
            let least = SOFTEST * target(seen).1;
            assert!((least..=1.0).contains(&shrink), "{shrink} of {least} in {window}");
            assert!((0..2).all(|side| seen[side] as f32 * shrink <= size[side] as f32 + 0.5), "{seen:?} by {shrink} in {size:?}");
            made += usize::from(size != there);
            there = size;
        }
        made
    }

    #[test]
    fn a_large_window_keeps_its_target() {
        let sizes = [(1440.0, 900.0), (2560.0, 1440.0), (2880.0, 1800.0), (3200.0, 1800.0), (3440.0, 1440.0), (3840.0, 2100.0), (3840.0, 2160.0), (5120.0, 2880.0)];
        let still = sizes.map(|size| targets(std::iter::repeat_n(size, 3600), |_| Vec2::ZERO));
        let slow = sizes.map(|size| targets(std::iter::repeat_n(size, 3600), |time| Vec2::new((time * 0.7).sin(), (time * 0.45).sin())));
        let fast = sizes.map(|size| targets(std::iter::repeat_n(size, 3600), |time| Vec2::new((time * 3.0).sin(), (time * 4.1).cos())));
        assert!([still, slow, fast].as_flattened().iter().all(|made| *made <= 6), "{still:?} {slow:?} {fast:?}");
    }

    #[test]
    fn a_window_that_is_resized_makes_few_targets() {
        let step = |step: u16| (1440.0 + f32::from(step) * 20.0, 900.0 + f32::from(step) * 10.5);
        let made = targets((0..=120).chain((0..120).rev()).map(step), |time| Vec2::splat((time * 3.0).sin()));
        assert!(made <= 30, "{made}");
    }
}
