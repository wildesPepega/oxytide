//! Draws the flood: swaps the two colours of everything that egui has painted left of the front. And keeps
//! a copy of the page, for a wall that flows in and for the detail view when it opens or closes.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eframe::egui::{self, Color32, Pos2, Rect};
use eframe::egui_glow;
use eframe::glow::{self, HasContext};

use crate::cover3d::{compile, shader_header};
use crate::flood::{Edge, Shore, Side, EDGE_POINTS};
use crate::theme::color::Duo;

/// How many points beyond the edge the mesh has to reach. The shader smooths the front over a pixel
/// across its slope, and it draws a curve through the points of the edge: in a window 2000 points high,
/// that lies up to three points beyond the straight line between two of them.
pub const SOFT: f32 = 6.0;

pub struct Frame {
    pub screen: Rect,
    pub edge: Edge,
    pub mesh: Vec<Pos2>,
    pub side: Side,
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
    cannot_keep: bool,
    /// A wall flows in in this frame, or the detail view opens or closes.
    needs_page: bool,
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

    /// The driver is known not to draw it before anything was tried.
    pub fn give_up(&self, why: String) {
        let mut shared = lock(&self.0);
        shared.say("draw the flood", why);
        shared.state = State::Failed;
    }

    /// Makes the shaders, with the window's context current. A frame that is arranged for the flood would come before
    /// the paint callback finds out that there are none.
    pub fn prepare(&self, gl: &glow::Context) {
        let mut shared = lock(&self.0);
        if shared.state != State::Untried {
            return;
        }
        let _ = check(gl);
        let made = shared.gpu(gl).map(drop);
        // SAFETY: the caller has made the context current.
        unsafe { let_go(gl) };
        // Whether it can be drawn is only known when it was.
        let Err(why) = made.and(check(gl)) else { return };
        if let Some(gpu) = shared.learn(Err(why)) {
            // SAFETY: as above.
            unsafe { gpu.delete(gl) };
        }
    }

    /// Saves what the next flood finds and what it leaves behind, as `before.rgba` and `after.rgba`, and the
    /// page below a moving wall as `page.rgba`.
    #[cfg(debug_assertions)]
    pub fn keep_pictures(&self, folder: std::path::PathBuf) {
        lock(&self.0).pictures = Some(folder);
    }

    /// Whether a wall can flow in over the page, and the detail view open out of it. If not, both have to fade.
    pub fn can_keep(&self) -> bool {
        !lock(&self.0).cannot_keep
    }

    pub fn has_page(&self) -> bool {
        lock(&self.0).gpu.as_ref().is_some_and(|gpu| gpu.page.is_some())
    }

    /// Holds the copy of an earlier frame for this one.
    pub fn still_needs_page(&self) {
        lock(&self.0).needs_page = true;
    }

    #[cfg(test)]
    pub fn fail_to_keep(&self) {
        lock(&self.0).cannot_keep = true;
    }

    /// As if the graphics card had a copy of the page.
    #[cfg(test)]
    pub fn hold_page(&self) {
        let mut gpu = tests::gpu();
        gpu.page = Some((gpu.painted, [1440, 900]));
        lock(&self.0).gpu = Some(gpu);
    }

    /// Copies what `painter` has painted so far in `area`, for [`Self::curtain`] in the same frame or
    /// [`Self::opening`] in the next ones.
    pub fn keep(&self, painter: &egui::Painter, area: Rect) {
        lock(&self.0).needs_page = true;
        self.draw_on(painter, area, move |shared, gl, info| {
            #[cfg(debug_assertions)]
            if let Some(folder) = &shared.pictures {
                keep_picture(gl, window(info), &folder.join("page.rgba"));
            }
            // SAFETY: as in `try_draw`.
            shared.keep(gl, info, |gpu, gl, size| unsafe { gpu.keep(gl, size, pixels(area, info)) });
        });
    }

    /// Draws the copy on the page's side of the edge.
    pub fn curtain(&self, painter: &egui::Painter, shore: Shore) {
        self.draw_on(painter, shore.area, move |shared, gl, info| {
            // SAFETY: as in `try_draw`.
            shared.keep(gl, info, |gpu, gl, size| unsafe { gpu.curtain(gl, size, info, &shore) });
        });
    }

    /// Draws the copy between the two edges, or everywhere else.
    pub fn opening(&self, painter: &egui::Painter, left: Edge, right: Edge, is_between: bool) {
        self.draw_on(painter, painter.ctx().screen_rect(), move |shared, gl, info| {
            // SAFETY: as in `try_draw`.
            shared.keep(gl, info, |gpu, gl, size| unsafe {
                gpu.opening(gl, size, info, [&left, &right], is_between);
                Ok(())
            });
        });
    }

    /// Frees the copy, unless something has needed it in this frame.
    pub fn free_page(&self, painter: &egui::Painter) {
        let mut shared = lock(&self.0);
        let is_needed = std::mem::take(&mut shared.needs_page);
        if is_needed || shared.gpu.as_ref().is_none_or(|gpu| gpu.page.is_none()) {
            return;
        }
        drop(shared);
        self.draw_on(painter, painter.ctx().screen_rect(), |shared, gl, _| {
            if let Some(gpu) = &mut shared.gpu {
                // SAFETY: as in `try_draw`.
                unsafe { gpu.forget_page(gl) };
            }
        });
    }

    /// Floods what `painter` has painted so far, and all that lies below it.
    pub fn flood(&self, painter: &egui::Painter, frame: Frame) {
        self.draw_on(painter, frame.screen, move |shared, gl, info| shared.draw(gl, info, &frame));
    }

    fn draw_on(&self, painter: &egui::Painter, rect: Rect, draw: impl Fn(&mut Shared, &glow::Context, &egui::PaintCallbackInfo) + Send + Sync + 'static) {
        let shared = self.0.clone();
        let ctx = painter.ctx().clone();
        let callback = move |info: egui::PaintCallbackInfo, painter: &egui_glow::Painter| {
            let mut shared = lock(&shared);
            let before = (shared.state, shared.cannot_keep);
            draw(&mut shared, painter.gl(), &info);
            // the app arranges the next frame without what has failed
            if before != (shared.state, shared.cannot_keep) && (shared.state == State::Failed || shared.cannot_keep) {
                ctx.request_repaint();
            }
        };
        painter.add(egui::PaintCallback { rect, callback: Arc::new(egui_glow::CallbackFn::new(callback)) });
    }
}

/// The left, bottom, right and top end of `area` in the window, in the pixels that egui clips it to.
fn pixels(area: Rect, info: &egui::PaintCallbackInfo) -> [i32; 4] {
    let [width, height] = window(info);
    let pixel = |points: f32, most: i32| ((points * info.pixels_per_point).round() as i32).clamp(0, most);
    [pixel(area.left(), width), height - pixel(area.bottom(), height), pixel(area.right(), width), height - pixel(area.top(), height)]
}

/// The corners of the same pixels, in points. Those of `area` can lie half a pixel beside them.
fn corners(area: Rect, info: &egui::PaintCallbackInfo) -> [Pos2; 4] {
    let [left, bottom, right, top] = pixels(area, info);
    let height = window(info)[1];
    [(left, top), (right, top), (right, bottom), (left, bottom)].map(|(x, y)| Pos2::new(x as f32, (height - y) as f32) / info.pixels_per_point)
}

pub fn window(info: &egui::PaintCallbackInfo) -> [i32; 2] {
    info.screen_size_px.map(|side| i32::try_from(side).unwrap_or(0))
}

impl Shared {
    fn draw(&mut self, gl: &glow::Context, info: &egui::PaintCallbackInfo, frame: &Frame) {
        let [width, height] = window(info);
        if self.state == State::Failed || width == 0 || height == 0 {
            return;
        }
        #[cfg(debug_assertions)]
        let pictures = self.pictures.take();
        #[cfg(debug_assertions)]
        if let Some(folder) = pictures.as_ref().filter(|_| !matches!(frame.side, Side::RightOf(_))) {
            keep_picture(gl, [width, height], &folder.join("before.rgba"));
        }
        let result = self.try_draw(gl, [width, height], info, frame);
        if let Some(gpu) = self.learn(result) {
            // SAFETY: as in `try_draw`.
            unsafe { gpu.delete(gl) };
        }
        #[cfg(debug_assertions)]
        if matches!(frame.side, Side::LeftOf(_)) {
            self.pictures = pictures;
        } else if let Some(folder) = &pictures {
            keep_picture(gl, [width, height], &folder.join("after.rgba"));
        }
    }

    /// Runs one of the steps with the copy. After a failure, walls and the detail view fade for good.
    fn keep(&mut self, gl: &glow::Context, info: &egui::PaintCallbackInfo, step: impl FnOnce(&mut Gpu, &glow::Context, [i32; 2]) -> Result<(), String>) {
        let size = window(info);
        if self.state == State::Failed || self.cannot_keep || size.contains(&0) {
            return;
        }
        let _ = check(gl);
        let result = self.gpu(gl).and_then(|gpu| {
            let done = step(gpu, gl, size);
            // SAFETY: as in `try_draw`.
            unsafe { let_go(gl) };
            done.and(check(gl))
        });
        if let Err(why) = result {
            self.say("keep the page", why);
            self.cannot_keep = true;
            if let Some(gpu) = &mut self.gpu {
                // SAFETY: as in `try_draw`.
                unsafe { gpu.forget_page(gl) };
            }
        }
    }

    /// Without what draws the copy there still is a flood.
    fn gpu(&mut self, gl: &glow::Context) -> Result<&mut Gpu, String> {
        let gpu = if let Some(gpu) = self.gpu.take() {
            gpu
        } else {
            let (gpu, of_copy) = Gpu::new(gl)?;
            if let Err(why) = of_copy {
                self.say("keep the page", why);
                self.cannot_keep = true;
            }
            gpu
        };
        Ok(self.gpu.insert(gpu))
    }

    fn say(&mut self, what: &str, why: String) {
        if !self.said.contains(&why) {
            log::warn!("could not {what}: {why}");
            self.said.push(why);
        }
    }

    /// Answers what has to be deleted.
    fn learn(&mut self, result: Result<(), String>) -> Option<Gpu> {
        let Err(why) = result else {
            self.state = State::Works;
            return None;
        };
        self.say("draw the flood", why);
        if self.state == State::Untried {
            self.state = State::Failed;
            return self.gpu.take();
        }
        if let Some(gpu) = &mut self.gpu {
            // the copy can be what failed: the next frame makes it anew
            gpu.size = [0, 0];
        }
        None
    }

    fn try_draw(&mut self, gl: &glow::Context, size: [i32; 2], info: &egui::PaintCallbackInfo, frame: &Frame) -> Result<(), String> {
        // an error from before is not one of the flood
        let _ = check(gl);
        let gpu = self.gpu(gl)?;
        // SAFETY: egui calls this with its context current, and the objects are from this context.
        unsafe {
            if let Side::LeftOf(shore) = &frame.side {
                // on the edge, a tile is both what lies on the wall and what lies on the page
                for tile in &shore.tiles {
                    gpu.keep_more(gl, pixels(*tile, info));
                }
            }
            let furthest = frame.mesh.iter().map(|point| point.x).fold(0.0, f32::max);
            let columns = ((furthest * info.pixels_per_point).ceil() as i32 + 1).clamp(1, size[0]);
            gpu.copy(gl, size, columns);
            let drawn = check(gl).map(|()| gpu.paint(gl, size, info, frame));
            let_go(gl);
            drawn.and_then(|()| check(gl))
        }
    }
}

/// Leaves nothing of ours bound for egui.
pub unsafe fn let_go(gl: &glow::Context) {
    unsafe {
        gl.bind_vertex_array(None);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
        for unit in [glow::TEXTURE2, glow::TEXTURE1, glow::TEXTURE0] {
            gl.active_texture(unit);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
        gl.use_program(None);
    }
}

/// The first of the errors that OpenGL has noted, and none is left after it.
pub fn check(gl: &glow::Context) -> Result<(), String> {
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

pub enum Made {
    Program(glow::Program),
    Vertices(glow::VertexArray),
    Points(glow::Buffer),
    Texture(glow::Texture),
    Pixels(glow::Renderbuffer),
    Frame(glow::Framebuffer),
}

pub unsafe fn delete(gl: &glow::Context, made: Vec<Made>) {
    for one in made {
        unsafe {
            match one {
                Made::Program(program) => gl.delete_program(program),
                Made::Vertices(vertices) => gl.delete_vertex_array(vertices),
                Made::Points(points) => gl.delete_buffer(points),
                Made::Texture(texture) => gl.delete_texture(texture),
                Made::Pixels(pixels) => gl.delete_renderbuffer(pixels),
                Made::Frame(frame) => gl.delete_framebuffer(frame),
            }
        }
    }
}

struct Gpu {
    /// All of it but the page.
    made: Vec<Made>,
    flood: glow::Program,
    /// What draws the copy, if both compile.
    of_copy: Option<OfCopy>,
    vertices: glow::VertexArray,
    points: glow::Buffer,
    /// What egui has painted, as large as the window.
    painted: glow::Texture,
    size: [i32; 2],
    /// The page below a wall that flows in, or the view that was there before, in a window of this size.
    page: Option<(glow::Texture, [i32; 2])>,
    /// The front in the first row, the edge of the wall in the second. Or the two edges of the opening.
    edges: glow::Texture,
}

#[derive(Clone, Copy)]
struct OfCopy {
    curtain: glow::Program,
    opening: glow::Program,
}

impl Gpu {
    /// Also answers what is wrong with the programs for the copy.
    fn new(gl: &glow::Context) -> Result<(Self, Result<(), String>), String> {
        let mut made = Vec::new();
        match Self::make(gl, &mut made) {
            Ok((gpu, of_copy)) => Ok((Self { made, ..gpu }, of_copy)),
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

    unsafe fn delete(mut self, gl: &glow::Context) {
        unsafe {
            self.forget_page(gl);
            delete(gl, self.made);
        }
    }

    fn make(gl: &glow::Context, made: &mut Vec<Made>) -> Result<(Self, Result<(), String>), String> {
        let header = shader_header(gl)?;
        // SAFETY: as in `try_draw`.
        unsafe {
            let mut program = |main: &str| {
                let program = compile(gl, header, VERTEX, &format!("{EDGES}{main}"))?;
                made.push(Made::Program(program));
                gl.use_program(Some(program));
                for (unit, name) in ["u_painted", "u_edges", "u_page"].into_iter().enumerate() {
                    gl.uniform_1_i32(gl.get_uniform_location(program, name).as_ref(), unit as i32);
                }
                Ok::<_, String>(program)
            };
            let flood = program(FLOOD)?;
            let of_copy = program(CURTAIN).and_then(|curtain| Ok(OfCopy { curtain, opening: program(OPENING)? }));
            let vertices = gl.create_vertex_array()?;
            made.push(Made::Vertices(vertices));
            let points = gl.create_buffer()?;
            made.push(Made::Points(points));
            gl.bind_vertex_array(Some(vertices));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(points));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
            let edges = texture(gl)?;
            made.push(Made::Texture(edges));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::R32F as i32, EDGE_POINTS as i32, 2, 0, glow::RED, glow::FLOAT, glow::PixelUnpackData::Slice(None));
            let painted = texture(gl)?;
            made.push(Made::Texture(painted));
            let (of_copy, problem) = match of_copy {
                Ok(of_copy) => (Some(of_copy), Ok(())),
                Err(why) => (None, Err(why)),
            };
            Ok((Self { made: Vec::new(), flood, of_copy, vertices, points, painted, size: [0, 0], page: None, edges }, problem))
        }
    }

    /// Copies this many columns of the window, from the left.
    unsafe fn copy(&mut self, gl: &glow::Context, size: [i32; 2], columns: i32) {
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.painted));
            if self.size != size {
                self.size = size;
                make_room(gl, size);
            }
            gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 0, 0, columns, size[1]);
        }
    }

    unsafe fn keep(&mut self, gl: &glow::Context, size: [i32; 2], area: [i32; 4]) -> Result<(), String> {
        if self.of_copy.is_none() {
            return Ok(());
        }
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            if self.page.is_none_or(|(_, of)| of != size) {
                self.forget_page(gl);
                let page = texture(gl)?;
                make_room(gl, size);
                self.page = Some((page, size));
            }
            self.keep_more(gl, area);
        }
        Ok(())
    }

    /// Copies another part of the window to the page.
    unsafe fn keep_more(&self, gl: &glow::Context, [left, bottom, right, top]: [i32; 4]) {
        let Some((page, _)) = self.page else { return };
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(page));
            gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, left, bottom, left, bottom, right - left, top - bottom);
        }
    }

    unsafe fn forget_page(&mut self, gl: &glow::Context) {
        if let Some((page, _)) = self.page.take() {
            unsafe { gl.delete_texture(page) };
        }
    }

    unsafe fn curtain(&self, gl: &glow::Context, size: [i32; 2], info: &egui::PaintCallbackInfo, shore: &Shore) -> Result<(), String> {
        let (Some(OfCopy { curtain, .. }), Some((page, _))) = (self.of_copy, self.page) else { return Err("there is no copy of it".into()) };
        unsafe {
            self.start(gl, curtain, page, size, info.pixels_per_point);
            self.set_edge(gl, 1, &shore.edge);
            gl.uniform_1_i32(gl.get_uniform_location(curtain, "u_mirrored").as_ref(), i32::from(shore.mirrored));
            self.rectangle(gl, shore.area, info);
        }
        Ok(())
    }

    /// Without a copy of this window, what is below can be seen.
    unsafe fn opening(&self, gl: &glow::Context, size: [i32; 2], info: &egui::PaintCallbackInfo, edges: [&Edge; 2], is_between: bool) {
        let (Some(OfCopy { opening, .. }), Some((page, _))) = (self.of_copy, self.page.filter(|(_, of)| *of == size)) else { return };
        unsafe {
            self.start(gl, opening, page, size, info.pixels_per_point);
            for (row, edge) in (0..).zip(edges) {
                self.set_edge(gl, row, edge);
            }
            gl.uniform_1_i32(gl.get_uniform_location(opening, "u_is_between").as_ref(), i32::from(is_between));
            self.rectangle(gl, Rect::EVERYTHING, info);
        }
    }

    unsafe fn paint(&self, gl: &glow::Context, size: [i32; 2], info: &egui::PaintCallbackInfo, frame: &Frame) {
        unsafe {
            self.start(gl, self.flood, self.painted, size, info.pixels_per_point);
            self.set_edge(gl, 0, &frame.edge);
            let place = |name| gl.get_uniform_location(self.flood, name);
            let (side, shore) = match &frame.side {
                Side::Everywhere => (0, None),
                Side::LeftOf(shore) => (1, Some(shore)),
                Side::RightOf(shore) => (2, Some(shore)),
            };
            gl.uniform_1_i32(place("u_side").as_ref(), side);
            if let Some(Shore { area, edge, mirrored, .. }) = shore {
                // Without a curtain the whole wall can be seen in this frame.
                let beyond = if *mirrored { area.left() - SOFT } else { area.right() + SOFT };
                self.set_edge(gl, 1, &self.page.map_or([beyond; EDGE_POINTS], |_| *edge));
                gl.uniform_1_i32(place("u_mirrored").as_ref(), i32::from(*mirrored));
                let [left, bottom, right, top] = pixels(*area, info).map(|side| side as f32);
                gl.uniform_4_f32(place("u_area").as_ref(), left, bottom, right, top);
                gl.active_texture(glow::TEXTURE2);
                gl.bind_texture(glow::TEXTURE_2D, self.page.map(|(page, _)| page));
            }
            let colors = [("u_dark", frame.ground.dark), ("u_light", frame.ground.light), ("u_flood_dark", frame.flood.dark), ("u_flood_light", frame.flood.light)];
            for (name, color) in colors {
                let [r, g, b] = rgb(color);
                gl.uniform_3_f32(place(name).as_ref(), r, g, b);
            }
            self.triangles(gl, &frame.mesh);
        }
    }

    unsafe fn start(&self, gl: &glow::Context, program: glow::Program, painted: glow::Texture, [width, height]: [i32; 2], pixels_per_point: f32) {
        unsafe {
            gl.viewport(0, 0, width, height);
            gl.use_program(Some(program));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(painted));
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(self.edges));
            gl.uniform_2_f32(gl.get_uniform_location(program, "u_size").as_ref(), width as f32, height as f32);
            gl.uniform_1_f32(gl.get_uniform_location(program, "u_pixels_per_point").as_ref(), pixels_per_point);
        }
    }

    /// The texture of the edges is bound.
    unsafe fn set_edge(&self, gl: &glow::Context, row: i32, edge: &Edge) {
        let edge = edge.map(f32::to_ne_bytes);
        unsafe {
            gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, row, EDGE_POINTS as i32, 1, glow::RED, glow::FLOAT, glow::PixelUnpackData::Slice(Some(edge.as_flattened())));
        }
    }

    unsafe fn rectangle(&self, gl: &glow::Context, area: Rect, info: &egui::PaintCallbackInfo) {
        let corners = corners(area, info);
        unsafe { self.triangles(gl, &[0, 1, 2, 0, 2, 3].map(|corner: usize| corners[corner])) };
    }

    unsafe fn triangles(&self, gl: &glow::Context, corners: &[Pos2]) {
        let mut points = Vec::with_capacity(8 * corners.len());
        for point in corners {
            points.extend(point.x.to_ne_bytes());
            points.extend(point.y.to_ne_bytes());
        }
        unsafe {
            gl.bind_vertex_array(Some(self.vertices));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.points));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &points, glow::STREAM_DRAW);
            gl.draw_arrays(glow::TRIANGLES, 0, corners.len() as i32);
        }
    }
}

/// Gives the bound texture the size of the window.
unsafe fn make_room(gl: &glow::Context, [width, height]: [i32; 2]) {
    // OpenGL ES copies no alpha out of a window that has none
    unsafe { gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGB8 as i32, width, height, 0, glow::RGB, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None)) };
}

/// A new one, bound, whose pixels are read as they are.
pub unsafe fn texture(gl: &glow::Context) -> Result<glow::Texture, String> {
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

const EDGES: &str = "
uniform sampler2D u_painted;
uniform highp sampler2D u_edges;
uniform vec2 u_size;
uniform float u_pixels_per_point;
uniform bool u_mirrored;
out vec4 o_color;
float place(int point, int edge) {
    return texelFetch(u_edges, ivec2(clamp(point, 0, textureSize(u_edges, 0).x - 1), edge), 0).r * u_pixels_per_point;
}
// how many pixels this one lies left of an edge
float left_of(int edge) {
    float rows = float(textureSize(u_edges, 0).x - 1);
    float row = clamp((1.0 - gl_FragCoord.y / u_size.y) * rows, 0.0, rows);
    int above = int(min(floor(row), rows - 1.0));
    // a Catmull-Rom spline: straight pieces would show at the tips of the waves
    float a = place(above - 1, edge), b = place(above, edge), c = place(above + 1, edge), d = place(above + 2, edge);
    vec3 k = 0.5 * vec3(d - a + 3.0 * (b - c), 2.0 * a - 5.0 * b + 4.0 * c - d, c - a);
    float t = row - float(above);
    float line = ((k.x * t + k.y) * t + k.z) * t + b;
    float slope = ((3.0 * k.x * t + 2.0 * k.y) * t + k.z) * rows / u_size.y;
    return (line - gl_FragCoord.x) / sqrt(1.0 + slope * slope);
}
// the same for the edge of the wall, on its own side
float into_wall() {
    return u_mirrored ? -left_of(1) : left_of(1);
}
";

const FLOOD: &str = "
uniform sampler2D u_page;
uniform int u_side;
uniform vec4 u_area;
uniform vec3 u_dark;
uniform vec3 u_light;
uniform vec3 u_flood_dark;
uniform vec3 u_flood_light;
void main() {
    // the share of this pixel that belongs to the side
    float part = 1.0;
    if (u_side != 0) {
        bool in_area = all(greaterThan(gl_FragCoord.xy, u_area.xy)) && all(lessThan(gl_FragCoord.xy, u_area.zw));
        float wall = in_area ? clamp(into_wall() + 0.5, 0.0, 1.0) : 0.0;
        part = u_side == 1 ? wall : 1.0 - wall;
        if (part == 0.0) discard;
    }
    vec3 painted = texelFetch(u_painted, ivec2(gl_FragCoord.xy), 0).rgb;
    vec3 own = painted;
    if (part < 1.0) {
        // The curtain has mixed wall and page here, and only one of them may be a cover.
        vec3 page = texelFetch(u_page, ivec2(gl_FragCoord.xy), 0).rgb;
        own = u_side == 2 ? page : clamp((painted - (1.0 - part) * page) / part, 0.0, 1.0);
    }
    vec3 axis = u_light - u_dark;
    float share = clamp(dot(own - u_dark, axis) / max(dot(axis, axis), 1e-4), 0.0, 1.0);
    vec3 swapped = mix(u_flood_light, u_flood_dark, share);
    float inside = clamp(left_of(0) + 0.5, 0.0, 1.0);
    o_color = part < 1.0 ? vec4(painted + inside * part * (swapped - own), 1.0) : vec4(swapped * inside, inside);
}
";

const CURTAIN: &str = "
void main() {
    float page = clamp(0.5 - into_wall(), 0.0, 1.0);
    o_color = vec4(texelFetch(u_painted, ivec2(gl_FragCoord.xy), 0).rgb * page, page);
}
";

const OPENING: &str = "
uniform bool u_is_between;
void main() {
    // a difference, so that nothing is left of the opening where both edges lie in the same place
    float right_of_left = clamp(0.5 - left_of(0), 0.0, 1.0);
    float right_of_right = clamp(0.5 - left_of(1), 0.0, 1.0);
    float open = max(right_of_left - right_of_right, 0.0);
    float share = u_is_between ? open : 1.0 - open;
    o_color = vec4(texelFetch(u_painted, ivec2(gl_FragCoord.xy), 0).rgb * share, share);
}
";

#[cfg(test)]
pub mod tests {
    use std::cell::Cell;
    use std::ffi::{c_void, CStr};
    use std::num::NonZeroU32;

    use super::*;

    /// Something is in the graphics card, for a window of this size.
    pub(super) fn gpu() -> Gpu {
        let name = NonZeroU32::MIN;
        Gpu {
            made: Vec::new(),
            flood: glow::NativeProgram(name),
            of_copy: Some(OfCopy { curtain: glow::NativeProgram(name), opening: glow::NativeProgram(name) }),
            vertices: glow::NativeVertexArray(name),
            points: glow::NativeBuffer(name),
            painted: glow::NativeTexture(name),
            size: [1440, 900],
            page: None,
            edges: glow::NativeTexture(name),
        }
    }

    /// As much of OpenGL as [`Gpu::new`] needs. What it was asked to do is in [`ASKED`].
    pub fn driver(version: &'static CStr, compiles: bool) -> glow::Context {
        ASKED.set(Asked { version, compiles, compiled: 0, programs: 0, bound: [0; 4] });
        // SAFETY: each function has the signature of the one it stands for, and glow does not call one that is missing.
        unsafe { glow::Context::from_loader_function(stand_in) }
    }

    #[derive(Clone, Copy, Debug)]
    pub struct Asked {
        version: &'static CStr,
        compiles: bool,
        pub compiled: u32,
        /// Made and not deleted.
        pub programs: i32,
        /// The program, the vertices, the buffer and the texture.
        pub bound: [u32; 4],
    }

    thread_local! {
        pub static ASKED: Cell<Asked> = const { Cell::new(Asked { version: c"", compiles: true, compiled: 0, programs: 0, bound: [0; 4] }) };
    }

    fn note(change: impl FnOnce(&mut Asked)) {
        let mut asked = ASKED.get();
        change(&mut asked);
        ASKED.set(asked);
    }

    fn stand_in(name: &str) -> *const c_void {
        extern "system" fn get_string(_: u32) -> *const u8 { ASKED.get().version.as_ptr().cast() }
        unsafe extern "system" fn get_integer(_: u32, to: *mut i32) { unsafe { *to = 0 } }
        extern "system" fn get_error() -> u32 { glow::NO_ERROR }
        extern "system" fn create_program() -> u32 { note(|asked| asked.programs += 1); 1 }
        extern "system" fn delete_program(_: u32) { note(|asked| asked.programs -= 1) }
        extern "system" fn create_shader(_: u32) -> u32 { 1 }
        extern "system" fn shader_source(_: u32, _: i32, _: *const *const u8, _: *const i32) {}
        extern "system" fn compile_shader(_: u32) { note(|asked| asked.compiled += 1) }
        unsafe extern "system" fn get_shader(_: u32, what: u32, to: *mut i32) {
            unsafe { *to = i32::from(what == glow::COMPILE_STATUS && ASKED.get().compiles) }
        }
        unsafe extern "system" fn get_program(_: u32, _: u32, to: *mut i32) { unsafe { *to = 1 } }
        extern "system" fn with_shader(_: u32, _: u32) {}
        extern "system" fn on_one(_: u32) {}
        extern "system" fn no_place(_: u32, _: *const u8) -> i32 { -1 }
        unsafe extern "system" fn generate(_: i32, to: *mut u32) { unsafe { *to = 1 } }
        extern "system" fn use_program(program: u32) { note(|asked| asked.bound[0] = program) }
        extern "system" fn bind_vertices(vertices: u32) { note(|asked| asked.bound[1] = vertices) }
        extern "system" fn bind_buffer(_: u32, buffer: u32) { note(|asked| asked.bound[2] = buffer) }
        extern "system" fn bind_texture(_: u32, texture: u32) { note(|asked| asked.bound[3] = texture) }
        extern "system" fn attribute(_: u32, _: i32, _: u32, _: u8, _: i32, _: *const c_void) {}
        extern "system" fn texture_parameter(_: u32, _: u32, _: i32) {}
        extern "system" fn texture_image(_: u32, _: i32, _: i32, _: i32, _: i32, _: i32, _: u32, _: u32, _: *const c_void) {}
        match name {
            "glGetString" => get_string as *const c_void,
            "glGetIntegerv" => get_integer as *const c_void,
            "glGetError" => get_error as *const c_void,
            "glCreateProgram" => create_program as *const c_void,
            "glDeleteProgram" => delete_program as *const c_void,
            "glCreateShader" => create_shader as *const c_void,
            "glShaderSource" => shader_source as *const c_void,
            "glCompileShader" => compile_shader as *const c_void,
            "glGetShaderiv" => get_shader as *const c_void,
            "glGetProgramiv" => get_program as *const c_void,
            "glAttachShader" | "glDetachShader" => with_shader as *const c_void,
            "glDeleteShader" | "glLinkProgram" | "glActiveTexture" | "glEnableVertexAttribArray" => on_one as *const c_void,
            "glGetUniformLocation" => no_place as *const c_void,
            "glGenVertexArrays" | "glGenBuffers" | "glGenTextures" => generate as *const c_void,
            "glUseProgram" => use_program as *const c_void,
            "glBindVertexArray" => bind_vertices as *const c_void,
            "glBindBuffer" => bind_buffer as *const c_void,
            "glBindTexture" => bind_texture as *const c_void,
            "glVertexAttribPointer" => attribute as *const c_void,
            "glTexParameteri" => texture_parameter as *const c_void,
            "glTexImage2D" => texture_image as *const c_void,
            _ => std::ptr::null(),
        }
    }

    #[test]
    fn what_is_made_before_the_first_frame_is_what_draws() {
        let gl = driver(c"3.3", true);
        let painter = Painter::default();
        painter.prepare(&gl);
        assert_eq!(painter.state(), State::Untried, "nothing was drawn yet");
        assert_eq!((ASKED.get().compiled, ASKED.get().bound), (6, [0; 4]));
        lock(&painter.0).gpu(&gl).map(drop).unwrap();
        painter.prepare(&gl);
        assert_eq!((ASKED.get().compiled, ASKED.get().programs), (6, 3), "not a second time");
    }

    fn shared(state: State) -> Shared {
        Shared { state, gpu: Some(gpu()), ..Default::default() }
    }

    #[test]
    fn the_curtain_covers_the_pixels_that_were_copied() {
        let everything = Rect::from_min_size(Pos2::ZERO, egui::vec2(1152.0, 720.0));
        let info = egui::PaintCallbackInfo { viewport: everything, clip_rect: everything, pixels_per_point: 1.25, screen_size_px: [1440, 900] };
        // 295.5, 100.5, 1200.5 and 640.5 pixels
        let area = Rect::from_min_max(Pos2::new(236.4, 80.4), Pos2::new(960.4, 512.4));
        let [left, bottom, right, top] = pixels(area, &info);
        assert_eq!([left, 900 - top, right, 900 - bottom], [296, 101, 1201, 641]);
        let [first, _, last, _] = corners(area, &info).map(|corner| corner * 1.25);
        assert!((first - Pos2::new(296.0, 101.0)).length() < 1e-3 && (last - Pos2::new(1201.0, 641.0)).length() < 1e-3, "{first} {last}");
    }

    #[test]
    fn a_driver_that_fails_at_first_is_not_asked_again() {
        let mut shared = shared(State::Untried);
        assert!(shared.learn(Err("no shaders".into())).is_some(), "nobody deletes it");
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
