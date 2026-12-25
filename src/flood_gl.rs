//! Draws the flood: swaps the two colours of everything that egui has painted left of the front.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eframe::egui::{self, Color32, Pos2, Rect};
use eframe::egui_glow;
use eframe::glow::{self, HasContext};

use crate::cover3d::{compile, shader_header};
use crate::flood::{Edge, EDGE_POINTS};
use crate::theme::color::Duo;

/// How many points beyond the edge the mesh has to reach. The shader smooths the front over a pixel
/// across its slope, and it draws a curve through the points of the edge: in a window 2000 points high,
/// that lies up to three points beyond the straight line between two of them.
pub const SOFT: f32 = 6.0;

pub struct Frame {
    pub screen: Rect,
    pub edge: Edge,
    pub mesh: Vec<Pos2>,
    /// The two colours that egui has painted with.
    pub ground: Duo,
    /// What the flood shows instead, `light` for `dark` and `dark` for `light`.
    pub flood: Duo,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Untried,
    Works,
    Failed,
}

/// Belongs to one window.
#[derive(Default)]
pub struct Painter(Arc<Mutex<Shared>>);

#[derive(Default)]
struct Shared {
    state: State,
    gpu: Option<Gpu>,
    /// What the log has already.
    said: Vec<String>,
    #[cfg(debug_assertions)]
    pictures: Option<std::path::PathBuf>,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Painter {
    pub fn state(&self) -> State {
        lock(&self.0).state
    }

    #[cfg(test)]
    pub fn set_state(&self, state: State) {
        lock(&self.0).state = state;
    }

    /// Saves what the next flood finds and what it leaves behind, as `before.rgba` and `after.rgba`.
    #[cfg(debug_assertions)]
    pub fn keep_pictures(&self, folder: std::path::PathBuf) {
        lock(&self.0).pictures = Some(folder);
    }

    /// Floods what `painter` has painted so far, and all that lies below it.
    pub fn flood(&self, painter: &egui::Painter, frame: Frame) {
        let shared = self.0.clone();
        let ctx = painter.ctx().clone();
        painter.add(egui::PaintCallback {
            rect: frame.screen,
            callback: Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
                let mut shared = lock(&shared);
                shared.draw(painter.gl(), &info, &frame);
                if shared.state == State::Failed {
                    ctx.request_repaint();
                }
            })),
        });
    }
}

impl Shared {
    fn draw(&mut self, gl: &glow::Context, info: &egui::PaintCallbackInfo, frame: &Frame) {
        let [width, height] = info.screen_size_px.map(|side| i32::try_from(side).unwrap_or(0));
        if self.state == State::Failed || width == 0 || height == 0 {
            return;
        }
        #[cfg(debug_assertions)]
        let pictures = self.pictures.take();
        #[cfg(debug_assertions)]
        if let Some(folder) = &pictures {
            keep_picture(gl, [width, height], &folder.join("before.rgba"));
        }
        let result = self.try_draw(gl, [width, height], info.pixels_per_point, frame);
        self.learn(result);
        #[cfg(debug_assertions)]
        if let Some(folder) = &pictures {
            keep_picture(gl, [width, height], &folder.join("after.rgba"));
        }
    }

    fn learn(&mut self, result: Result<(), String>) {
        let Err(why) = result else {
            self.state = State::Works;
            return;
        };
        if !self.said.contains(&why) {
            log::warn!("could not draw the flood: {why}");
            self.said.push(why);
        }
        if self.state == State::Untried {
            (self.state, self.gpu) = (State::Failed, None);
        }
        if let Some(gpu) = &mut self.gpu {
            // the copy can be what failed: the next frame makes it anew
            gpu.size = [0, 0];
        }
    }

    fn try_draw(&mut self, gl: &glow::Context, size: [i32; 2], pixels_per_point: f32, frame: &Frame) -> Result<(), String> {
        // an error from before is not one of the flood
        let _ = check(gl);
        let gpu = match &mut self.gpu {
            Some(gpu) => gpu,
            None => self.gpu.insert(Gpu::new(gl)?),
        };
        // SAFETY: egui calls this with its context current, and the objects are from this context.
        unsafe {
            let furthest = frame.mesh.iter().map(|point| point.x).fold(0.0, f32::max);
            let columns = ((furthest * pixels_per_point).ceil() as i32 + 1).clamp(1, size[0]);
            gpu.copy(gl, size, columns);
            let drawn = check(gl).map(|()| gpu.paint(gl, size, pixels_per_point, frame));
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            for unit in [glow::TEXTURE1, glow::TEXTURE0] {
                gl.active_texture(unit);
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
            gl.use_program(None);
            drawn.and_then(|()| check(gl))
        }
    }
}

/// The first of the errors that OpenGL has noted, and none is left after it.
fn check(gl: &glow::Context) -> Result<(), String> {
    let mut first = Ok(());
    // A lost context reports the same one for ever.
    for _ in 0..8 {
        // SAFETY: only asks for a number.
        match unsafe { gl.get_error() } {
            glow::NO_ERROR => break,
            error => first = first.and(Err(format!("OpenGL error {error:#06x}"))),
        }
    }
    first
}

struct Gpu {
    program: glow::Program,
    vertices: glow::VertexArray,
    points: glow::Buffer,
    /// What egui has painted, as large as the window.
    painted: glow::Texture,
    size: [i32; 2],
    edge: glow::Texture,
}

impl Gpu {
    fn new(gl: &glow::Context) -> Result<Self, String> {
        let header = shader_header(gl)?;
        // SAFETY: as in `try_draw`.
        unsafe {
            let program = compile(gl, header, VERTEX, FRAGMENT)?;
            gl.use_program(Some(program));
            for (unit, name) in ["u_painted", "u_edge"].into_iter().enumerate() {
                gl.uniform_1_i32(gl.get_uniform_location(program, name).as_ref(), unit as i32);
            }
            let vertices = gl.create_vertex_array()?;
            let points = gl.create_buffer()?;
            gl.bind_vertex_array(Some(vertices));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(points));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            let edge = texture(gl)?;
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::R32F as i32, EDGE_POINTS as i32, 1, 0, glow::RED, glow::FLOAT, glow::PixelUnpackData::Slice(None));
            let painted = texture(gl)?;
            Ok(Self { program, vertices, points, painted, size: [0, 0], edge })
        }
    }

    /// Copies this many columns of the window, from the left.
    unsafe fn copy(&mut self, gl: &glow::Context, size: [i32; 2], columns: i32) {
        let [width, height] = size;
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.painted));
            if self.size != size {
                self.size = size;
                // OpenGL ES copies no alpha out of a window that has none
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGB8 as i32, width, height, 0, glow::RGB, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            }
            gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 0, 0, columns, height);
        }
    }

    unsafe fn paint(&self, gl: &glow::Context, [width, height]: [i32; 2], pixels_per_point: f32, frame: &Frame) {
        unsafe {
            gl.viewport(0, 0, width, height);
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.edge));
            let edge = frame.edge.map(f32::to_ne_bytes);
            gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, EDGE_POINTS as i32, 1, glow::RED, glow::FLOAT, glow::PixelUnpackData::Slice(Some(edge.as_flattened())));

            let place = |name| gl.get_uniform_location(self.program, name);
            gl.uniform_2_f32(place("u_size").as_ref(), width as f32, height as f32);
            gl.uniform_1_f32(place("u_pixels_per_point").as_ref(), pixels_per_point);
            let colors = [("u_dark", frame.ground.dark), ("u_light", frame.ground.light), ("u_flood_dark", frame.flood.dark), ("u_flood_light", frame.flood.light)];
            for (name, color) in colors {
                let [r, g, b] = rgb(color);
                gl.uniform_3_f32(place(name).as_ref(), r, g, b);
            }

            let mut points = Vec::with_capacity(8 * frame.mesh.len());
            for point in &frame.mesh {
                points.extend(point.x.to_ne_bytes());
                points.extend(point.y.to_ne_bytes());
            }
            gl.bind_vertex_array(Some(self.vertices));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.points));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &points, glow::STREAM_DRAW);
            gl.draw_arrays(glow::TRIANGLES, 0, frame.mesh.len() as i32);
        }
    }
}

/// A new one, bound, whose pixels are read as they are.
unsafe fn texture(gl: &glow::Context) -> Result<glow::Texture, String> {
    unsafe {
        let texture = gl.create_texture()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        for (key, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
            (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, key, value as i32);
        }
        Ok(texture)
    }
}

fn rgb(color: Color32) -> [f32; 3] {
    [color.r(), color.g(), color.b()].map(|part| f32::from(part) / 255.0)
}

/// The window from the bottom row up, four bytes per pixel.
#[cfg(debug_assertions)]
fn keep_picture(gl: &glow::Context, [width, height]: [i32; 2], path: &std::path::Path) {
    let mut pixels = vec![0; width as usize * height as usize * 4];
    // SAFETY: the buffer has room for the whole window.
    unsafe { gl.read_pixels(0, 0, width, height, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut pixels))) };
    if let Err(error) = std::fs::write(path, pixels) {
        log::warn!("{}: {error}", path.display());
    }
}

const VERTEX: &str = "
layout(location = 0) in vec2 a_point;
uniform vec2 u_size;
uniform float u_pixels_per_point;
void main() {
    vec2 place = a_point * u_pixels_per_point / u_size * 2.0 - 1.0;
    gl_Position = vec4(place.x, -place.y, 0.0, 1.0);
}
";

const FRAGMENT: &str = "
uniform sampler2D u_painted;
uniform highp sampler2D u_edge;
uniform vec2 u_size;
uniform float u_pixels_per_point;
uniform vec3 u_dark;
uniform vec3 u_light;
uniform vec3 u_flood_dark;
uniform vec3 u_flood_light;
out vec4 o_color;
float edge(int row) {
    return texelFetch(u_edge, ivec2(clamp(row, 0, textureSize(u_edge, 0).x - 1), 0), 0).r * u_pixels_per_point;
}
void main() {
    vec3 painted = texelFetch(u_painted, ivec2(gl_FragCoord.xy), 0).rgb;
    vec3 axis = u_light - u_dark;
    float share = clamp(dot(painted - u_dark, axis) / max(dot(axis, axis), 1e-4), 0.0, 1.0);

    float rows = float(textureSize(u_edge, 0).x - 1);
    float row = clamp((1.0 - gl_FragCoord.y / u_size.y) * rows, 0.0, rows);
    int above = int(min(floor(row), rows - 1.0));
    // a Catmull-Rom spline: straight pieces would show at the tips of the waves
    float a = edge(above - 1), b = edge(above), c = edge(above + 1), d = edge(above + 2);
    vec3 k = 0.5 * vec3(d - a + 3.0 * (b - c), 2.0 * a - 5.0 * b + 4.0 * c - d, c - a);
    float t = row - float(above);
    float front = ((k.x * t + k.y) * t + k.z) * t + b;
    float slope = ((3.0 * k.x * t + 2.0 * k.y) * t + k.z) * rows / u_size.y;
    float inside = clamp((front - gl_FragCoord.x) / sqrt(1.0 + slope * slope) + 0.5, 0.0, 1.0);
    o_color = vec4(mix(u_flood_light, u_flood_dark, share) * inside, inside);
}
";

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    /// Something is in the graphics card, for a window of this size.
    fn shared(state: State) -> Shared {
        let name = NonZeroU32::MIN;
        let gpu = Gpu {
            program: glow::NativeProgram(name),
            vertices: glow::NativeVertexArray(name),
            points: glow::NativeBuffer(name),
            painted: glow::NativeTexture(name),
            size: [1440, 900],
            edge: glow::NativeTexture(name),
        };
        Shared { state, gpu: Some(gpu), ..Default::default() }
    }

    #[test]
    fn a_driver_that_fails_at_first_is_not_asked_again() {
        let mut shared = shared(State::Untried);
        shared.learn(Err("no shaders".into()));
        assert!(shared.state == State::Failed && shared.gpu.is_none());

        let mut shared = self::shared(State::Untried);
        shared.learn(Ok(()));
        shared.learn(Err("out of memory".into()));
        shared.learn(Err("out of memory".into()));
        assert_eq!((shared.state, shared.said.len()), (State::Works, 1));
    }

    #[test]
    fn a_texture_that_failed_is_made_again() {
        let mut shared = shared(State::Works);
        shared.learn(Ok(()));
        assert_eq!(shared.gpu.as_ref().unwrap().size, [1440, 900]);
        shared.learn(Err("out of memory".into()));
        assert_eq!(shared.gpu.unwrap().size, [0, 0]);
    }
}
