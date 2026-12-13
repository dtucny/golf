//! WebGL, for a WebAssembly module with no generated glue.
//!
//! In the browser the compositor's OpenGL calls leave the module as imports
//! from a module named `golf_gl`, which the page provides: each takes the
//! number the page gave a WebGL context, and the numbers it gave that
//! context's textures, programs and so on. `golf-player.js` in `golf-wasm`
//! is such a page's side.
//!
//! This is the part of `glow`'s interface the compositor uses, with the same
//! names, so the compositor is one piece of code for both.

use std::collections::HashSet;

#[link(wasm_import_module = "golf_gl")]
extern "C" {
    /// 1 for WebGL 1, 2 for WebGL 2.
    fn gl_version(ctx: u32) -> u32;
    /// Writes the extensions' names, with spaces between, into `cap` bytes
    /// at `ptr`, and returns how many bytes the whole text is.
    fn gl_extensions(ctx: u32, ptr: *mut u8, cap: usize) -> usize;
    fn gl_get_i32(ctx: u32, name: u32) -> i32;
    /// As `gl_extensions`, for `getParameter` of a name that gives text.
    fn gl_get_string(ctx: u32, name: u32, ptr: *mut u8, cap: usize) -> usize;

    /// Makes an object and returns its number, or 0. `kind` is one of the
    /// `KIND_` constants; `arg` is a shader's type.
    fn gl_create(ctx: u32, kind: u32, arg: u32) -> u32;
    fn gl_delete(ctx: u32, kind: u32, id: u32);

    fn gl_bind_buffer(ctx: u32, target: u32, id: u32);
    fn gl_buffer_data(ctx: u32, target: u32, ptr: *const u8, len: usize, usage: u32);
    fn gl_bind_texture(ctx: u32, target: u32, id: u32);
    fn gl_active_texture(ctx: u32, unit: u32);
    /// `ptr` is 0 for a texture with nothing in it yet.
    fn gl_tex_image_2d(
        ctx: u32,
        target: u32,
        level: i32,
        internal: i32,
        width: i32,
        height: i32,
        format: u32,
        ty: u32,
        ptr: *const u8,
        len: usize,
    );
    fn gl_tex_parameter_i32(ctx: u32, target: u32, name: u32, value: i32);
    fn gl_bind_framebuffer(ctx: u32, target: u32, id: u32);
    fn gl_framebuffer_texture_2d(
        ctx: u32,
        target: u32,
        attachment: u32,
        texture_target: u32,
        texture: u32,
        level: i32,
    );
    fn gl_check_framebuffer_status(ctx: u32, target: u32) -> u32;

    fn gl_clear_color(ctx: u32, r: f32, g: f32, b: f32, a: f32);
    fn gl_clear(ctx: u32, mask: u32);
    fn gl_viewport(ctx: u32, x: i32, y: i32, width: i32, height: i32);
    fn gl_enable(ctx: u32, what: u32);
    fn gl_disable(ctx: u32, what: u32);
    fn gl_blend_func(ctx: u32, src: u32, dst: u32);
    fn gl_draw_arrays(ctx: u32, mode: u32, first: i32, count: i32);
    fn gl_finish(ctx: u32);
    fn gl_pixel_store_i32(ctx: u32, name: u32, value: i32);
    fn gl_read_pixels(
        ctx: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        format: u32,
        ty: u32,
        ptr: *mut u8,
        len: usize,
    );

    fn gl_shader_source(ctx: u32, shader: u32, ptr: *const u8, len: usize);
    fn gl_compile_shader(ctx: u32, shader: u32);
    fn gl_shader_compiled(ctx: u32, shader: u32) -> u32;
    fn gl_shader_log(ctx: u32, shader: u32, ptr: *mut u8, cap: usize) -> usize;
    fn gl_attach_shader(ctx: u32, program: u32, shader: u32);
    fn gl_bind_attrib_location(ctx: u32, program: u32, index: u32, ptr: *const u8, len: usize);
    fn gl_link_program(ctx: u32, program: u32);
    fn gl_program_linked(ctx: u32, program: u32) -> u32;
    fn gl_program_log(ctx: u32, program: u32, ptr: *mut u8, cap: usize) -> usize;
    /// The uniform's number, or 0 when the program has none of that name.
    fn gl_uniform_location(ctx: u32, program: u32, ptr: *const u8, len: usize) -> u32;
    fn gl_use_program(ctx: u32, program: u32);

    fn gl_uniform_1f(ctx: u32, location: u32, x: f32);
    fn gl_uniform_1fv(ctx: u32, location: u32, ptr: *const f32, count: usize);
    fn gl_uniform_1i(ctx: u32, location: u32, x: i32);
    fn gl_uniform_2f(ctx: u32, location: u32, x: f32, y: f32);
    fn gl_uniform_4f(ctx: u32, location: u32, x: f32, y: f32, z: f32, w: f32);
    fn gl_enable_vertex_attrib_array(ctx: u32, index: u32);
    fn gl_vertex_attrib_pointer(
        ctx: u32,
        index: u32,
        size: i32,
        ty: u32,
        normalized: u32,
        stride: i32,
        offset: i32,
    );
}

const KIND_BUFFER: u32 = 0;
const KIND_TEXTURE: u32 = 1;
const KIND_FRAMEBUFFER: u32 = 2;
const KIND_PROGRAM: u32 = 3;
const KIND_SHADER: u32 = 4;

pub const ALPHA: u32 = 0x1906;
pub const ARRAY_BUFFER: u32 = 0x8892;
pub const BLEND: u32 = 0x0BE2;
pub const CLAMP_TO_EDGE: u32 = 0x812F;
pub const COLOR_ATTACHMENT0: u32 = 0x8CE0;
pub const COLOR_BUFFER_BIT: u32 = 0x4000;
pub const CULL_FACE: u32 = 0x0B44;
pub const DEPTH_TEST: u32 = 0x0B71;
pub const DITHER: u32 = 0x0BD0;
pub const FLOAT: u32 = 0x1406;
pub const FRAGMENT_SHADER: u32 = 0x8B30;
pub const FRAMEBUFFER: u32 = 0x8D40;
pub const FRAMEBUFFER_COMPLETE: u32 = 0x8CD5;
pub const MAX_FRAGMENT_UNIFORM_VECTORS: u32 = 0x8DFD;
pub const MAX_TEXTURE_SIZE: u32 = 0x0D33;
pub const NEAREST: u32 = 0x2600;
pub const ONE: u32 = 1;
pub const ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
pub const PACK_ALIGNMENT: u32 = 0x0D05;
pub const RENDERER: u32 = 0x1F01;
pub const RGBA: u32 = 0x1908;
pub const SCISSOR_TEST: u32 = 0x0C11;
pub const SRGB8_ALPHA8: u32 = 0x8C43;
pub const SRGB_ALPHA: u32 = 0x8C42;
pub const STATIC_DRAW: u32 = 0x88E4;
pub const TEXTURE0: u32 = 0x84C0;
pub const TEXTURE_2D: u32 = 0x0DE1;
pub const TEXTURE_MAG_FILTER: u32 = 0x2800;
pub const TEXTURE_MIN_FILTER: u32 = 0x2801;
pub const TEXTURE_WRAP_S: u32 = 0x2802;
pub const TEXTURE_WRAP_T: u32 = 0x2803;
pub const TRIANGLE_STRIP: u32 = 0x0005;
pub const UNPACK_ALIGNMENT: u32 = 0x0CF5;
pub const UNSIGNED_BYTE: u32 = 0x1401;
pub const VERSION: u32 = 0x1F02;
pub const VERTEX_SHADER: u32 = 0x8B31;

macro_rules! handles {
    ($($name:ident)*) => {$(
        /// The number the page gave one of a context's objects.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub struct $name(u32);
    )*};
}
handles!(Buffer Texture Framebuffer Program Shader UniformLocation);

/// The pixels a texture is filled from.
pub enum PixelUnpackData<'a> {
    Slice(Option<&'a [u8]>),
}

/// Where pixels read back are put.
pub enum PixelPackData<'a> {
    Slice(Option<&'a mut [u8]>),
}

/// Which OpenGL ES a context is the equal of.
pub struct Version {
    pub major: u32,
}

/// A WebGL context the page holds.
pub struct Context {
    id: u32,
    extensions: HashSet<String>,
}

/// Reads text the page writes: `ask` is given somewhere to write and how
/// much room there is, and says how long the whole text is.
fn text(ask: impl Fn(*mut u8, usize) -> usize) -> String {
    let mut buffer = vec![0u8; 1024];
    let len = ask(buffer.as_mut_ptr(), buffer.len());
    if len > buffer.len() {
        buffer.resize(len, 0);
        ask(buffer.as_mut_ptr(), buffer.len());
    }
    buffer.truncate(len);
    String::from_utf8_lossy(&buffer).into_owned()
}

fn made<T>(id: u32, wrap: fn(u32) -> T, what: &str) -> Result<T, String> {
    if id == 0 {
        Err(format!("could not make a {what}"))
    } else {
        Ok(wrap(id))
    }
}

// Every method is `unsafe` only to match `glow`, whose are: the page checks
// each number it is given.
#[allow(clippy::missing_safety_doc, clippy::too_many_arguments)]
impl Context {
    /// The context the page calls `id`: the first argument of every import.
    pub fn new(id: u32) -> Context {
        // SAFETY: the import writes no more than the room it is told of.
        let names = text(|ptr, cap| unsafe { gl_extensions(id, ptr, cap) });
        Context {
            id,
            extensions: names.split_whitespace().map(str::to_string).collect(),
        }
    }

    /// WebGL 1 does what OpenGL ES 2 does, and WebGL 2 what OpenGL ES 3 does.
    pub fn version(&self) -> Version {
        // SAFETY: an import with plain arguments.
        let webgl = unsafe { gl_version(self.id) };
        Version { major: webgl + 1 }
    }

    pub fn supported_extensions(&self) -> &HashSet<String> {
        &self.extensions
    }

    pub unsafe fn get_parameter_i32(&self, name: u32) -> i32 {
        gl_get_i32(self.id, name)
    }

    pub unsafe fn get_parameter_string(&self, name: u32) -> String {
        text(|ptr, cap| gl_get_string(self.id, name, ptr, cap))
    }

    pub unsafe fn create_buffer(&self) -> Result<Buffer, String> {
        made(gl_create(self.id, KIND_BUFFER, 0), Buffer, "buffer")
    }

    pub unsafe fn bind_buffer(&self, target: u32, buffer: Option<Buffer>) {
        gl_bind_buffer(self.id, target, buffer.map_or(0, |b| b.0));
    }

    pub unsafe fn buffer_data_u8_slice(&self, target: u32, data: &[u8], usage: u32) {
        gl_buffer_data(self.id, target, data.as_ptr(), data.len(), usage);
    }

    pub unsafe fn delete_buffer(&self, buffer: Buffer) {
        gl_delete(self.id, KIND_BUFFER, buffer.0);
    }

    pub unsafe fn create_texture(&self) -> Result<Texture, String> {
        made(gl_create(self.id, KIND_TEXTURE, 0), Texture, "texture")
    }

    pub unsafe fn bind_texture(&self, target: u32, texture: Option<Texture>) {
        gl_bind_texture(self.id, target, texture.map_or(0, |t| t.0));
    }

    pub unsafe fn active_texture(&self, unit: u32) {
        gl_active_texture(self.id, unit);
    }

    pub unsafe fn tex_image_2d(
        &self,
        target: u32,
        level: i32,
        internal: i32,
        width: i32,
        height: i32,
        _border: i32,
        format: u32,
        ty: u32,
        pixels: PixelUnpackData,
    ) {
        let PixelUnpackData::Slice(pixels) = pixels;
        let (ptr, len) = pixels.map_or((std::ptr::null(), 0), |p| (p.as_ptr(), p.len()));
        gl_tex_image_2d(
            self.id, target, level, internal, width, height, format, ty, ptr, len,
        );
    }

    pub unsafe fn tex_parameter_i32(&self, target: u32, name: u32, value: i32) {
        gl_tex_parameter_i32(self.id, target, name, value);
    }

    pub unsafe fn delete_texture(&self, texture: Texture) {
        gl_delete(self.id, KIND_TEXTURE, texture.0);
    }

    pub unsafe fn create_framebuffer(&self) -> Result<Framebuffer, String> {
        made(
            gl_create(self.id, KIND_FRAMEBUFFER, 0),
            Framebuffer,
            "framebuffer",
        )
    }

    pub unsafe fn bind_framebuffer(&self, target: u32, framebuffer: Option<Framebuffer>) {
        gl_bind_framebuffer(self.id, target, framebuffer.map_or(0, |f| f.0));
    }

    pub unsafe fn framebuffer_texture_2d(
        &self,
        target: u32,
        attachment: u32,
        texture_target: u32,
        texture: Option<Texture>,
        level: i32,
    ) {
        gl_framebuffer_texture_2d(
            self.id,
            target,
            attachment,
            texture_target,
            texture.map_or(0, |t| t.0),
            level,
        );
    }

    pub unsafe fn check_framebuffer_status(&self, target: u32) -> u32 {
        gl_check_framebuffer_status(self.id, target)
    }

    pub unsafe fn delete_framebuffer(&self, framebuffer: Framebuffer) {
        gl_delete(self.id, KIND_FRAMEBUFFER, framebuffer.0);
    }

    pub unsafe fn clear_color(&self, r: f32, g: f32, b: f32, a: f32) {
        gl_clear_color(self.id, r, g, b, a);
    }

    pub unsafe fn clear(&self, mask: u32) {
        gl_clear(self.id, mask);
    }

    pub unsafe fn viewport(&self, x: i32, y: i32, width: i32, height: i32) {
        gl_viewport(self.id, x, y, width, height);
    }

    pub unsafe fn enable(&self, what: u32) {
        gl_enable(self.id, what);
    }

    pub unsafe fn disable(&self, what: u32) {
        gl_disable(self.id, what);
    }

    pub unsafe fn blend_func(&self, src: u32, dst: u32) {
        gl_blend_func(self.id, src, dst);
    }

    pub unsafe fn draw_arrays(&self, mode: u32, first: i32, count: i32) {
        gl_draw_arrays(self.id, mode, first, count);
    }

    pub unsafe fn finish(&self) {
        gl_finish(self.id);
    }

    pub unsafe fn pixel_store_i32(&self, name: u32, value: i32) {
        gl_pixel_store_i32(self.id, name, value);
    }

    pub unsafe fn read_pixels(
        &self,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        format: u32,
        ty: u32,
        pixels: PixelPackData,
    ) {
        let PixelPackData::Slice(Some(pixels)) = pixels else {
            return;
        };
        gl_read_pixels(
            self.id,
            x,
            y,
            width,
            height,
            format,
            ty,
            pixels.as_mut_ptr(),
            pixels.len(),
        );
    }

    pub unsafe fn create_program(&self) -> Result<Program, String> {
        made(gl_create(self.id, KIND_PROGRAM, 0), Program, "program")
    }

    pub unsafe fn create_shader(&self, kind: u32) -> Result<Shader, String> {
        made(gl_create(self.id, KIND_SHADER, kind), Shader, "shader")
    }

    pub unsafe fn shader_source(&self, shader: Shader, source: &str) {
        gl_shader_source(self.id, shader.0, source.as_ptr(), source.len());
    }

    pub unsafe fn compile_shader(&self, shader: Shader) {
        gl_compile_shader(self.id, shader.0);
    }

    pub unsafe fn get_shader_compile_status(&self, shader: Shader) -> bool {
        gl_shader_compiled(self.id, shader.0) != 0
    }

    pub unsafe fn get_shader_info_log(&self, shader: Shader) -> String {
        text(|ptr, cap| gl_shader_log(self.id, shader.0, ptr, cap))
    }

    pub unsafe fn attach_shader(&self, program: Program, shader: Shader) {
        gl_attach_shader(self.id, program.0, shader.0);
    }

    pub unsafe fn delete_shader(&self, shader: Shader) {
        gl_delete(self.id, KIND_SHADER, shader.0);
    }

    pub unsafe fn bind_attrib_location(&self, program: Program, index: u32, name: &str) {
        gl_bind_attrib_location(self.id, program.0, index, name.as_ptr(), name.len());
    }

    pub unsafe fn link_program(&self, program: Program) {
        gl_link_program(self.id, program.0);
    }

    pub unsafe fn get_program_link_status(&self, program: Program) -> bool {
        gl_program_linked(self.id, program.0) != 0
    }

    pub unsafe fn get_program_info_log(&self, program: Program) -> String {
        text(|ptr, cap| gl_program_log(self.id, program.0, ptr, cap))
    }

    pub unsafe fn get_uniform_location(
        &self,
        program: Program,
        name: &str,
    ) -> Option<UniformLocation> {
        let id = gl_uniform_location(self.id, program.0, name.as_ptr(), name.len());
        (id != 0).then_some(UniformLocation(id))
    }

    pub unsafe fn use_program(&self, program: Option<Program>) {
        gl_use_program(self.id, program.map_or(0, |p| p.0));
    }

    pub unsafe fn delete_program(&self, program: Program) {
        gl_delete(self.id, KIND_PROGRAM, program.0);
    }

    pub unsafe fn uniform_1_f32(&self, location: Option<&UniformLocation>, x: f32) {
        if let Some(location) = location {
            gl_uniform_1f(self.id, location.0, x);
        }
    }

    pub unsafe fn uniform_1_f32_slice(&self, location: Option<&UniformLocation>, v: &[f32]) {
        if let Some(location) = location {
            gl_uniform_1fv(self.id, location.0, v.as_ptr(), v.len());
        }
    }

    pub unsafe fn uniform_1_i32(&self, location: Option<&UniformLocation>, x: i32) {
        if let Some(location) = location {
            gl_uniform_1i(self.id, location.0, x);
        }
    }

    pub unsafe fn uniform_2_f32(&self, location: Option<&UniformLocation>, x: f32, y: f32) {
        if let Some(location) = location {
            gl_uniform_2f(self.id, location.0, x, y);
        }
    }

    pub unsafe fn uniform_4_f32(
        &self,
        location: Option<&UniformLocation>,
        x: f32,
        y: f32,
        z: f32,
        w: f32,
    ) {
        if let Some(location) = location {
            gl_uniform_4f(self.id, location.0, x, y, z, w);
        }
    }

    pub unsafe fn enable_vertex_attrib_array(&self, index: u32) {
        gl_enable_vertex_attrib_array(self.id, index);
    }

    pub unsafe fn vertex_attrib_pointer_f32(
        &self,
        index: u32,
        size: i32,
        ty: u32,
        normalized: bool,
        stride: i32,
        offset: i32,
    ) {
        gl_vertex_attrib_pointer(
            self.id,
            index,
            size,
            ty,
            u32::from(normalized),
            stride,
            offset,
        );
    }
}
