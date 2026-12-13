//! Draws GOLF overlays on a graphics chip, through OpenGL ES 2, OpenGL ES 3,
//! WebGL 1 or WebGL 2.
//!
//! The reference renderer does everything on the processor. Here the
//! processor still shapes text and turns outlines into coverage, and gives
//! the frame as a [`Plan`] of pieces ([`Scene::plan`]); the graphics chip
//! blurs, tints and composites them and converts the result to the
//! display's encoding. That suits a player that puts the picture straight
//! on the screen. Reading the picture back into memory can cost more than
//! drawing it on the processor would have: [`Compositor::pixels`] is for
//! tests.
//!
//! The picture is the reference renderer's to within a code value or two,
//! not to the bit: intermediate pictures here hold eight bits a sample.
//! Compositing still happens in linear light. Every surface drawn on is an
//! sRGB one, which the chip reads and writes as linear values, so it needs
//! OpenGL ES 3, WebGL 2 or the `EXT_sRGB` extension.
//!
//! What a plan cannot express (blend modes, outlines, backdrops, corner
//! pins, inline SVG, images, and blurs wider than the chip can take) arrives
//! in it as pictures the reference renderer drew, so every document is
//! drawn; only how much the chip saves differs. HDR documents are refused.
//!
//! The context is `glow`'s. In a WebAssembly module it is [`web::Context`]
//! instead, which hands each call to the page to make on a WebGL context,
//! so that the module needs no generated glue.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

#[cfg(not(target_arch = "wasm32"))]
use glow::HasContext;
use golf_core::Rational;
use golf_render::{
    blur_kernel, blur_passes, Encoding, Node, Pixels, Plan, PlanFilter, PlanOptions, RenderError,
    Scene, Tile,
};

#[cfg(not(target_arch = "wasm32"))]
pub mod egl;
#[cfg(target_arch = "wasm32")]
pub mod web;

// In a WebAssembly module the calls go to the page: see `web`.
#[cfg(target_arch = "wasm32")]
use web as glow;

/// The OpenGL context a compositor draws with: `glow`'s, or in a
/// WebAssembly module [`web::Context`].
pub type Context = glow::Context;
/// A framebuffer of that context.
pub type Framebuffer = glow::Framebuffer;

/// Why a frame could not be drawn.
#[derive(Debug)]
pub enum GlError {
    /// The context cannot do what the compositor needs.
    Unsupported(String),
    /// The document could not be planned.
    Render(RenderError),
    /// OpenGL refused something.
    Gl(String),
}

impl std::fmt::Display for GlError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            GlError::Unsupported(what) => write!(f, "not supported here: {what}"),
            GlError::Render(e) => write!(f, "{e}"),
            GlError::Gl(what) => write!(f, "OpenGL: {what}"),
        }
    }
}

impl std::error::Error for GlError {}

impl From<RenderError> for GlError {
    fn from(e: RenderError) -> Self {
        GlError::Render(e)
    }
}

/// Where a frame goes and in what form.
#[derive(Clone, Copy, Debug)]
pub struct Output {
    /// The framebuffer to draw on, of the scene's size: `None` for the
    /// context's own, which is the window or the canvas.
    pub framebuffer: Option<Framebuffer>,
    /// Whether the picture's top row is the framebuffer's last, as it is
    /// for a window or a canvas.
    pub flip_y: bool,
    /// Whether colour is written multiplied by alpha, as a canvas takes
    /// it, or straight.
    pub premultiplied: bool,
}

impl Output {
    /// A window or a canvas: the context's own framebuffer, bottom row
    /// first, premultiplied.
    pub const SCREEN: Output = Output {
        framebuffer: None,
        flip_y: true,
        premultiplied: true,
    };
}

/// A rectangle of frame pixels. It may run into the margin round the frame
/// that every surface has.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Area {
    fn is_empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    fn union(self, other: Area) -> Area {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Area {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    fn intersect(self, other: Area) -> Area {
        Area {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    fn grown(self, dx: i32, dy: i32) -> Area {
        Area {
            x0: self.x0 - dx,
            y0: self.y0 - dy,
            x1: self.x1 + dx,
            y1: self.y1 + dy,
        }
    }

    fn moved(self, dx: i32, dy: i32) -> Area {
        Area {
            x0: self.x0 + dx,
            y0: self.y0 + dy,
            x1: self.x1 + dx,
            y1: self.y1 + dy,
        }
    }
}

const EMPTY: Area = Area {
    x0: 0,
    y0: 0,
    x1: 0,
    y1: 0,
};

/// A texture and the framebuffer that draws to it.
#[derive(Clone, Copy)]
struct Target {
    texture: glow::Texture,
    framebuffer: glow::Framebuffer,
    width: i32,
    height: i32,
    /// Whether it holds values as they are written, and not as colours
    /// kept encoded: see [`Compositor::surface`].
    plain: bool,
}

/// A surface to draw on: a target, and the part of the frame it holds. The
/// target's first texel is the area's first pixel; the target may be larger
/// than the area.
#[derive(Clone, Copy)]
struct Surface {
    target: Target,
    area: Area,
}

/// A compiled program and where its uniforms are.
struct Program {
    id: glow::Program,
    uniforms: HashMap<&'static str, glow::UniformLocation>,
}

/// How many samples the blur programs take: a blur uses the smallest that
/// holds it.
const BLUR_SIZES: [usize; 5] = [4, 8, 16, 32, 64];

/// How far round the frame anything is drawn, in pixels, where textures
/// are large enough: see [`Compositor::room`].
const MARGIN: u32 = 64;

/// The step a surface's sides are sized to, in pixels: a few sizes are
/// then made and used again, where a moving picture's exact size changes
/// from frame to frame.
const GRID: i32 = 64;

/// How many surfaces are kept to be used again.
const KEPT: usize = 12;

/// Draws frames of one size on one OpenGL context.
pub struct Compositor {
    gl: glow::Context,
    /// The texture format of a surface: what `glTexImage2D` takes as the
    /// internal format and as the format.
    srgb: (u32, u32),
    max_texture: u32,
    max_samples: usize,
    mask: Program,
    picture: Program,
    copy: Program,
    present: Program,
    /// With `BLUR_SIZES`: a program for each number of samples, made when
    /// first needed.
    blurs: [Option<Program>; 5],
    quad: glow::Buffer,
    /// The frame's size, and how far round it anything is drawn.
    size: (u32, u32),
    margin: u32,
    /// Surfaces free to be drawn on.
    free: Vec<Target>,
    /// Tiles as textures, by key, with the frame each was last used in.
    tiles: HashMap<u64, (glow::Texture, u64)>,
    frames: u64,
    encoding: Encoding,
    /// The surface being drawn on.
    current: Cell<Option<Surface>>,
    /// What has been drawn on each surface since it was last emptied.
    painted: RefCell<HashMap<glow::Texture, Vec<Area>>>,
}

const VERTEX: &str = "
attribute vec2 pos;
uniform vec4 dst;
uniform vec2 size;
uniform float flip;
varying vec2 at;
void main() {
    at = dst.xy + pos * dst.zw;
    vec2 p = at / size * 2.0 - 1.0;
    gl_Position = vec4(p.x, p.y * flip, 0.0, 1.0);
}";

/// What every fragment shader starts with. `at` is the pixel being drawn,
/// carried from the rectangle's corners, and `uv` is where that pixel is
/// in the texture. A chip interpolates between corners only roughly, so
/// `at` is taken to the middle of its pixel before it is used: a fraction
/// of a texel's error there would otherwise blend neighbouring texels
/// into each other.
const PRECISION: &str = "
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
uniform sampler2D tex;
uniform vec2 shift;
uniform vec2 scale;
varying vec2 at;
#define uv ((floor(at) + 0.5 + shift) * scale)
";

/// The display's curve both ways. `curve` is 0 for sRGB's and 1 for a 2.4
/// gamma.
const CURVES: &str = "
uniform float curve;
vec3 decode(vec3 c) {
    c = max(c, 0.0);
    vec3 srgb = mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), step(0.04045, c));
    return mix(srgb, pow(c, vec3(2.4)), curve);
}
vec3 encode(vec3 c) {
    c = clamp(c, 0.0, 1.0);
    vec3 srgb = mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(0.0031308, c));
    return mix(srgb, pow(c, vec3(1.0 / 2.4)), curve);
}";

impl Compositor {
    /// Takes a context that is current on this thread, and stays so
    /// whenever the compositor is used.
    pub fn new(gl: Context) -> Result<Compositor, GlError> {
        // SAFETY: the caller's context is current; every call below is an
        // ordinary OpenGL call on objects this function makes.
        unsafe {
            let version = gl.version();
            let srgb = if version.major >= 3 {
                (glow::SRGB8_ALPHA8, glow::RGBA)
            } else if gl.supported_extensions().contains("GL_EXT_sRGB")
                || gl.supported_extensions().contains("EXT_sRGB")
            {
                (glow::SRGB_ALPHA, glow::SRGB_ALPHA)
            } else {
                return Err(GlError::Unsupported(
                    "sRGB framebuffers (OpenGL ES 3, WebGL 2 or EXT_sRGB)".to_string(),
                ));
            };
            let max_texture = gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE).max(0) as u32;
            // A blur program holds an offset and a weight for each sample.
            let uniforms = gl.get_parameter_i32(glow::MAX_FRAGMENT_UNIFORM_VECTORS);
            let room = (uniforms.max(0) as usize).saturating_sub(8) / 2;

            let quad = gl.create_buffer().map_err(GlError::Gl)?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(quad));
            let corners: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
            let bytes: Vec<u8> = corners.iter().flat_map(|v| v.to_ne_bytes()).collect();
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &bytes, glow::STATIC_DRAW);

            let mask = program(
                &gl,
                &format!(
                    "{PRECISION}
                    uniform vec4 colour;
                    void main() {{
                        float cover = texture2D(tex, uv).a;
                        if (cover == 0.0) discard;
                        gl_FragColor = colour * cover;
                    }}"
                ),
                &["colour"],
            )?;
            let picture = program(
                &gl,
                &format!(
                    "{PRECISION}{CURVES}
                    uniform float opacity;
                    void main() {{
                        vec4 t = texture2D(tex, uv);
                        if (t.a == 0.0) discard;
                        gl_FragColor = vec4(decode(t.rgb) * t.a, t.a) * opacity;
                    }}"
                ),
                &["opacity", "curve"],
            )?;
            let copy = program(
                &gl,
                &format!(
                    "{PRECISION}
                    uniform float opacity;
                    void main() {{
                        vec4 t = texture2D(tex, uv);
                        if (t.a == 0.0) discard;
                        gl_FragColor = t * opacity;
                    }}"
                ),
                &["opacity"],
            )?;
            let present = program(
                &gl,
                &format!(
                    "{PRECISION}{CURVES}
                    uniform float premultiplied;
                    void main() {{
                        vec4 t = texture2D(tex, uv);
                        vec3 c = t.a > 0.0 ? encode(t.rgb / t.a) : vec3(0.0);
                        gl_FragColor = vec4(c * mix(1.0, t.a, premultiplied), t.a);
                    }}"
                ),
                &["premultiplied", "curve"],
            )?;

            // What the context says and what it does can differ: check
            // that a surface really takes linear values and keeps them
            // encoded, which is what holds the dark end of a picture.
            let wrote = drawn_as(&gl, srgb, &copy, |gl| {
                gl.uniform_1_f32(copy.uniforms.get("opacity"), 1.0);
            })?;
            if !(180..=196).contains(&wrote) {
                return Err(GlError::Unsupported(
                    "sRGB framebuffers that encode what is drawn on them".to_string(),
                ));
            }
            // A chip may take a blur program and then fail to run it, a
            // long one above all, and say nothing. So each is tried once:
            // every sample taken from the same place must give the picture
            // back, scaled by what the weights add up to. Each program is
            // tried with a different sum, so that what the last one left
            // in memory cannot pass for the next one's answer.
            let mut blurs = [None, None, None, None, None];
            let mut max_samples = 0;
            for (i, (slot, n)) in blurs.iter_mut().zip(BLUR_SIZES).enumerate() {
                if n > room {
                    break;
                }
                let Ok(blur) = blur_program(&gl, n) else {
                    break;
                };
                let sum = (i + 2) as f32 / 8.0;
                let drawn = drawn_as(&gl, (glow::RGBA, glow::RGBA), &blur, |gl| {
                    gl.uniform_2_f32(blur.uniforms.get("step"), 0.0, 0.0);
                    gl.uniform_1_f32(blur.uniforms.get("shape"), 0.0);
                    gl.uniform_1_f32_slice(blur.uniforms.get("offsets"), &vec![0.0; n]);
                    gl.uniform_1_f32_slice(blur.uniforms.get("weights"), &vec![sum / n as f32; n]);
                })?;
                if (f32::from(drawn) - 128.0 * sum).abs() > 2.0 {
                    gl.delete_program(blur.id);
                    break;
                }
                *slot = Some(blur);
                max_samples = n;
            }
            Ok(Compositor {
                gl,
                srgb,
                max_texture,
                max_samples,
                mask,
                picture,
                copy,
                present,
                blurs,
                quad,
                size: (0, 0),
                margin: 0,
                free: Vec::new(),
                tiles: HashMap::new(),
                frames: 0,
                encoding: Encoding::Srgb,
                current: Cell::new(None),
                painted: RefCell::new(HashMap::new()),
            })
        }
    }

    /// The graphics chip and the OpenGL version, as the context names them.
    pub fn describe(&self) -> String {
        // SAFETY: the context is current, as `new` requires.
        unsafe {
            format!(
                "{}, {}",
                self.gl.get_parameter_string(glow::RENDERER),
                self.gl.get_parameter_string(glow::VERSION)
            )
        }
    }

    /// The context, for the caller to make its own framebuffers with.
    pub fn gl(&self) -> &Context {
        &self.gl
    }

    /// Draws the frame of `scene` with this presentation timestamp.
    pub fn draw(&mut self, scene: &Scene, pts: Rational, output: &Output) -> Result<(), GlError> {
        self.resize(scene.width(), scene.height())?;
        self.encoding = scene.colour_space().encoding;
        let options = PlanOptions {
            max_blur_samples: self.max_samples,
        };
        let plan = scene.plan(pts, &options)?;
        self.frames += 1;
        // SAFETY: the context is current, as `new` requires, and every
        // object used is one this compositor made on it.
        unsafe { self.carry_out(&plan, output) }
    }

    /// Draws a frame and reads it back: four bytes a pixel, red, green,
    /// blue and alpha, top row first, as [`golf_render::Surface::to_rgba`]
    /// gives it with `premultiplied` false. Slow: see the crate's notes.
    pub fn pixels(
        &mut self,
        scene: &Scene,
        pts: Rational,
        premultiplied: bool,
    ) -> Result<Vec<u8>, GlError> {
        let (w, h) = (scene.width() as i32, scene.height() as i32);
        // SAFETY: as in `draw`; the texture and framebuffer made here are
        // deleted before returning.
        unsafe {
            let gl = &self.gl;
            let texture = gl.create_texture().map_err(GlError::Gl)?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                w,
                h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            let framebuffer = gl.create_framebuffer().map_err(GlError::Gl)?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            let output = Output {
                framebuffer: Some(framebuffer),
                flip_y: false,
                premultiplied,
            };
            let drawn = self.draw(scene, pts, &output);
            let gl = &self.gl;
            let mut pixels = vec![0u8; (w * h * 4) as usize];
            if drawn.is_ok() {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
                gl.read_pixels(
                    0,
                    0,
                    w,
                    h,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut pixels)),
                );
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.delete_framebuffer(framebuffer);
            gl.delete_texture(texture);
            drawn.map(|()| pixels)
        }
    }

    /// Waits until everything drawn so far is finished, for timing.
    pub fn finish(&self) {
        // SAFETY: the context is current, as `new` requires.
        unsafe { self.gl.finish() }
    }

    /// Sets the frame's size.
    fn resize(&mut self, width: u32, height: u32) -> Result<(), GlError> {
        if width == 0 || height == 0 || width.max(height) > self.max_texture {
            return Err(GlError::Unsupported(format!(
                "a {width}x{height} frame: textures here go up to {}",
                self.max_texture
            )));
        }
        self.size = (width, height);
        self.margin = MARGIN.min((self.max_texture - width.max(height)) / 2);
        Ok(())
    }

    /// The frame.
    fn visible(&self) -> Area {
        Area {
            x0: 0,
            y0: 0,
            x1: self.size.0 as i32,
            y1: self.size.1 as i32,
        }
    }

    /// The frame and as far round it as anything is drawn: a shadow near
    /// the frame's edge is partly the shadow of what spread off it. One
    /// pixel inside the largest area a surface can hold, so that a surface
    /// has room for an empty edge.
    fn room(&self) -> Area {
        let m = (self.margin as i32 - 1).max(0);
        self.visible().grown(m, m)
    }

    /// An empty surface that holds `area` of the frame, which becomes the
    /// surface being drawn on.
    ///
    /// A surface is only as large as what it holds, to the next step of
    /// `GRID`. A chip that draws in tiles works through every tile of a
    /// surface each time the surface is drawn on, however little is drawn,
    /// so a surface the size of the frame for a line of text would cost
    /// more than the line does.
    ///
    /// A surface holds colours, linear and premultiplied, which the chip
    /// keeps encoded. A `plain` one holds values as they are written: the
    /// shape of a shadow, which is coverage and no colour. Reading a
    /// surface of colours means decoding every sample read, which a small
    /// chip does in the shader, and a blur reads many.
    unsafe fn surface(&mut self, area: Area, plain: bool) -> Result<Surface, GlError> {
        let m = self.margin as i32;
        let area = area.intersect(self.visible().grown(m, m));
        let most = self.max_texture as i32;
        let step = |n: i32| ((n.max(1) + GRID - 1) / GRID * GRID).min(most);
        let (width, height) = (step(area.x1 - area.x0), step(area.y1 - area.y0));
        let kept = self
            .free
            .iter()
            .position(|t| (t.width, t.height, t.plain) == (width, height, plain));
        let target = match kept {
            Some(i) => self.free.swap_remove(i),
            None => {
                let gl = &self.gl;
                let texture = gl.create_texture().map_err(GlError::Gl)?;
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                let (inside, format) = if plain {
                    (glow::RGBA, glow::RGBA)
                } else {
                    self.srgb
                };
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    inside as i32,
                    width,
                    height,
                    0,
                    format,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(None),
                );
                sampling(gl, glow::NEAREST);
                let framebuffer = gl.create_framebuffer().map_err(GlError::Gl)?;
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
                gl.framebuffer_texture_2d(
                    glow::FRAMEBUFFER,
                    glow::COLOR_ATTACHMENT0,
                    glow::TEXTURE_2D,
                    Some(texture),
                    0,
                );
                if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                    return Err(GlError::Unsupported("drawing to a texture".to_string()));
                }
                Target {
                    texture,
                    framebuffer,
                    width,
                    height,
                    plain,
                }
            }
        };
        let surface = Surface { target, area };
        self.onto(surface);
        // The whole of it, which a chip does without touching a pixel.
        self.gl.clear_color(0.0, 0.0, 0.0, 0.0);
        self.gl.clear(glow::COLOR_BUFFER_BIT);
        self.painted.borrow_mut().remove(&target.texture);
        Ok(surface)
    }

    /// Hands a surface back to be used again. Only a few are kept: sizes
    /// that are no longer asked for would otherwise pile up.
    unsafe fn release(&mut self, surface: Surface) {
        self.free.push(surface.target);
        if self.free.len() > KEPT {
            let oldest = self.free.remove(0);
            self.gl.delete_framebuffer(oldest.framebuffer);
            self.gl.delete_texture(oldest.texture);
        }
    }

    /// Starts drawing on a surface.
    unsafe fn onto(&self, surface: Surface) {
        let target = surface.target;
        self.gl
            .bind_framebuffer(glow::FRAMEBUFFER, Some(target.framebuffer));
        self.gl.viewport(0, 0, target.width, target.height);
        self.current.set(Some(surface));
    }

    /// The surface being drawn on.
    fn current(&self) -> Surface {
        self.current.get().expect("a surface is being drawn on")
    }

    /// Notes that `area` of the surface being drawn on is about to be
    /// drawn on, and says whether anything is there already.
    ///
    /// Where nothing is, the new pixels are written as they are, with no
    /// blending. That is not only quicker. A chip keeps a surface's colours
    /// encoded, eight bits a sample, but may blend them as eight-bit linear
    /// values, which have only a few steps at the dark end: a dark colour
    /// that is blended, even with nothing, comes out a different dark
    /// colour.
    fn overlaps(&self, area: Area) -> bool {
        let mut painted = self.painted.borrow_mut();
        let areas = painted.entry(self.current().target.texture).or_default();
        let overlaps = areas.iter().any(|a| !a.intersect(area).is_empty());
        areas.push(area);
        overlaps
    }

    /// Draws a rectangle of the surface being drawn on, `area` of the
    /// frame, with a program whose other uniforms are set.
    unsafe fn rect(&self, program: &Program, area: Area) {
        let gl = &self.gl;
        let onto = self.current();
        gl.uniform_4_f32(
            program.uniforms.get("dst"),
            (area.x0 - onto.area.x0) as f32,
            (area.y0 - onto.area.y0) as f32,
            (area.x1 - area.x0) as f32,
            (area.y1 - area.y0) as f32,
        );
        gl.uniform_2_f32(
            program.uniforms.get("size"),
            onto.target.width as f32,
            onto.target.height as f32,
        );
        gl.uniform_1_f32(program.uniforms.get("flip"), 1.0);
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
    }

    /// Says where a program finds its texture, a texel to a pixel: the
    /// texture's first texel is the frame pixel `first`, and it is
    /// `width` by `height` texels. `first` less the first pixel of what is
    /// drawn on is how far a pixel there is from its texel.
    unsafe fn source(
        &self,
        program: &Program,
        onto: (i32, i32),
        first: (i32, i32),
        size: (i32, i32),
    ) {
        let gl = &self.gl;
        gl.uniform_2_f32(
            program.uniforms.get("shift"),
            (onto.0 - first.0) as f32,
            (onto.1 - first.1) as f32,
        );
        gl.uniform_2_f32(
            program.uniforms.get("scale"),
            1.0 / size.0 as f32,
            1.0 / size.1 as f32,
        );
    }

    /// The texture is a tile, drawn on the surface being drawn on.
    unsafe fn read_tile(&self, program: &Program, tile: &Tile) {
        let onto = self.current().area;
        self.source(
            program,
            (onto.x0, onto.y0),
            (tile.x as i32, tile.y as i32),
            (tile.width as i32, tile.height as i32),
        );
    }

    /// The texture is another surface, drawn on the surface being drawn
    /// on where it is, or `dx` and `dy` pixels on from there.
    unsafe fn read_surface(&self, program: &Program, from: Surface, dx: i32, dy: i32) {
        let onto = self.current().area;
        self.source(
            program,
            (onto.x0, onto.y0),
            (from.area.x0 + dx, from.area.y0 + dy),
            (from.target.width, from.target.height),
        );
    }

    /// Makes a program current, with its texture on unit 0.
    unsafe fn using(&self, program: &Program, texture: glow::Texture, blend: bool) {
        let gl = &self.gl;
        gl.use_program(Some(program.id));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.uniform_1_i32(program.uniforms.get("tex"), 0);
        if blend {
            // Premultiplied source over.
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        } else {
            gl.disable(glow::BLEND);
        }
    }

    unsafe fn carry_out(&mut self, plan: &Plan, output: &Output) -> Result<(), GlError> {
        let gl = &self.gl;
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.quad));
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
        gl.disable(glow::DEPTH_TEST);
        gl.disable(glow::CULL_FACE);
        gl.disable(glow::SCISSOR_TEST);
        // Dithering would add noise the reference picture does not have.
        gl.disable(glow::DITHER);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);

        // Everything is composited on one surface, linear and
        // premultiplied, that holds no more of the frame than is drawn on.
        let shown = bounds(&plan.nodes).intersect(self.visible());
        let frame = if shown.is_empty() {
            None
        } else {
            let frame = self.surface(shown, false)?;
            self.nodes(&plan.nodes, frame)?;
            Some(frame)
        };

        // The screen takes it encoded.
        let gl = &self.gl;
        gl.bind_framebuffer(glow::FRAMEBUFFER, output.framebuffer);
        gl.viewport(0, 0, self.size.0 as i32, self.size.1 as i32);
        gl.clear_color(0.0, 0.0, 0.0, 0.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        if let Some(frame) = frame {
            self.using(&self.present, frame.target.texture, false);
            let p = &self.present;
            gl.uniform_1_f32(
                p.uniforms.get("premultiplied"),
                f32::from(u8::from(output.premultiplied)),
            );
            gl.uniform_1_f32(p.uniforms.get("curve"), self.curve());
            gl.uniform_4_f32(
                p.uniforms.get("dst"),
                shown.x0 as f32,
                shown.y0 as f32,
                (shown.x1 - shown.x0) as f32,
                (shown.y1 - shown.y0) as f32,
            );
            gl.uniform_2_f32(
                p.uniforms.get("size"),
                self.size.0 as f32,
                self.size.1 as f32,
            );
            self.source(
                p,
                (0, 0),
                (frame.area.x0, frame.area.y0),
                (frame.target.width, frame.target.height),
            );
            gl.uniform_1_f32(
                p.uniforms.get("flip"),
                if output.flip_y { -1.0 } else { 1.0 },
            );
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            self.release(frame);
        }
        self.current.set(None);

        // Textures of tiles this frame did not use.
        let now = self.frames;
        let gl = &self.gl;
        self.tiles.retain(|_, (texture, used)| {
            if *used != now {
                gl.delete_texture(*texture);
            }
            *used == now
        });
        Ok(())
    }

    /// 0 for the sRGB curve, 1 for a 2.4 gamma.
    fn curve(&self) -> f32 {
        match self.encoding {
            Encoding::Srgb => 0.0,
            _ => 1.0,
        }
    }

    /// A tile as a texture, made on first use.
    unsafe fn tile(&mut self, tile: &Tile) -> Result<glow::Texture, GlError> {
        let now = self.frames;
        if let Some((texture, used)) = self.tiles.get_mut(&tile.key) {
            *used = now;
            return Ok(*texture);
        }
        let gl = &self.gl;
        let texture = gl.create_texture().map_err(GlError::Gl)?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        let (format, bytes) = match &tile.pixels {
            Pixels::Coverage(bytes) => (glow::ALPHA, bytes),
            Pixels::Rgba(bytes) => (glow::RGBA, bytes),
        };
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            format as i32,
            tile.width as i32,
            tile.height as i32,
            0,
            format,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(bytes)),
        );
        sampling(gl, glow::NEAREST);
        self.tiles.insert(tile.key, (texture, now));
        Ok(texture)
    }

    /// Draws pieces, in order, over what `onto` holds.
    unsafe fn nodes(&mut self, nodes: &[Node], onto: Surface) -> Result<(), GlError> {
        for node in nodes {
            match node {
                Node::Mask { tile, colour } => self.mask(tile, *colour, onto)?,
                Node::Picture { tile } => {
                    let texture = self.tile(tile)?;
                    self.onto(onto);
                    self.using(&self.picture, texture, self.overlaps(place(tile)));
                    let p = &self.picture;
                    self.gl.uniform_1_f32(p.uniforms.get("opacity"), 1.0);
                    self.gl.uniform_1_f32(p.uniforms.get("curve"), self.curve());
                    self.read_tile(p, tile);
                    self.rect(p, place(tile));
                }
                Node::Group {
                    nodes,
                    filters,
                    opacity,
                } => {
                    // One shape with an opacity and nothing else is the
                    // shape in a fainter colour.
                    if let ([Node::Mask { tile, colour }], []) = (&nodes[..], &filters[..]) {
                        self.mask(tile, colour.map(|c| c * opacity), onto)?;
                    } else {
                        self.group(nodes, filters, *opacity, onto)?;
                    }
                }
            }
        }
        Ok(())
    }

    unsafe fn mask(&mut self, tile: &Tile, colour: [f32; 4], onto: Surface) -> Result<(), GlError> {
        let texture = self.tile(tile)?;
        self.onto(onto);
        self.using(&self.mask, texture, self.overlaps(place(tile)));
        let [r, g, b, a] = colour;
        self.gl
            .uniform_4_f32(self.mask.uniforms.get("colour"), r, g, b, a);
        self.read_tile(&self.mask, tile);
        self.rect(&self.mask, place(tile));
        Ok(())
    }

    /// Draws pieces on a surface of their own, filters that, and
    /// composites it over what `onto` holds.
    ///
    /// Every surface made here holds a pixel more each way than is drawn
    /// on it. A blur reads past what it writes, and a read past the edge
    /// of a surface gives the edge, which is then nothing.
    unsafe fn group(
        &mut self,
        nodes: &[Node],
        filters: &[PlanFilter],
        opacity: f32,
        onto: Surface,
    ) -> Result<(), GlError> {
        let room = self.room();
        let mut area = bounds(nodes).intersect(room);
        if area.is_empty() {
            return Ok(());
        }
        let mut own = self.surface(area.grown(1, 1), false)?;
        self.nodes(nodes, own)?;

        for (n, filter) in filters.iter().enumerate() {
            match *filter {
                PlanFilter::Blur { sigma_x, sigma_y } => {
                    (own, area) = self.blurred(own, area, sigma_x, (1, 0), false)?;
                    (own, area) = self.blurred(own, area, sigma_y, (0, 1), false)?;
                }
                PlanFilter::Shadow {
                    dx,
                    dy,
                    sigma_x,
                    sigma_y,
                    colour,
                } => {
                    // The shape, blurred across and then down. First the
                    // shape is taken off the picture, so that the blur
                    // reads plain values.
                    let shape = self.surface(area.grown(1, 1), true)?;
                    self.overlaps(area);
                    self.using(&self.copy, own.target.texture, false);
                    self.gl
                        .uniform_1_f32(self.copy.uniforms.get("opacity"), 1.0);
                    self.read_surface(&self.copy, own, 0, 0);
                    self.rect(&self.copy, area);
                    let (first, across) = self.blurred(shape, area, sigma_x, (1, 0), true)?;
                    let (second, soft) = self.blurred(first, across, sigma_y, (0, 1), true)?;

                    // Where the shadow lands.
                    let lands = soft.moved(dx, dy).intersect(room);
                    // The last filter of a group that is composited whole
                    // goes straight under the group where the group is
                    // going. Otherwise the two are put together first.
                    let last = n + 1 == filters.len() && opacity >= 1.0;
                    let under = if last {
                        self.onto(onto);
                        onto
                    } else {
                        self.surface(area.union(lands).grown(1, 1), false)?
                    };
                    if !lands.is_empty() {
                        self.using(&self.mask, second.target.texture, self.overlaps(lands));
                        let [r, g, b, a] = colour;
                        self.gl
                            .uniform_4_f32(self.mask.uniforms.get("colour"), r, g, b, a);
                        self.read_surface(&self.mask, second, dx, dy);
                        self.rect(&self.mask, lands);
                    }
                    self.release(second);
                    self.using(&self.copy, own.target.texture, self.overlaps(area));
                    self.gl
                        .uniform_1_f32(self.copy.uniforms.get("opacity"), 1.0);
                    self.read_surface(&self.copy, own, 0, 0);
                    self.rect(&self.copy, area);
                    self.release(own);
                    if last {
                        return Ok(());
                    }
                    own = under;
                    area = area.union(lands);
                }
            }
        }

        self.onto(onto);
        self.using(&self.copy, own.target.texture, self.overlaps(area));
        self.gl
            .uniform_1_f32(self.copy.uniforms.get("opacity"), opacity);
        self.read_surface(&self.copy, own, 0, 0);
        self.rect(&self.copy, area);
        self.release(own);
        Ok(())
    }

    /// Blurs a surface, which holds `area`, along one axis, and gives the
    /// surface the result is on and the area that holds. The surface given
    /// is handed back. With `shape`, the surfaces are plain ones, and only
    /// alpha is blurred and written.
    ///
    /// A blur that takes more samples than a program can is done as two or
    /// three shorter ones, one after another, each on a surface of its
    /// own: the reference renderer makes a wide blur of three boxes, and
    /// they need not all be run at once.
    unsafe fn blurred(
        &mut self,
        mut from: Surface,
        mut area: Area,
        sigma: f32,
        axis: (i32, i32),
        shape: bool,
    ) -> Result<(Surface, Area), GlError> {
        let passes = blur_passes(sigma, self.max_samples)
            .ok_or_else(|| GlError::Unsupported("a blur this wide".to_string()))?;
        let room = self.room();
        for (weights, before) in &passes {
            let reach = (*before).max(weights.len() - 1 - before) as i32;
            let wider = area.grown(reach * axis.0, reach * axis.1).intersect(room);
            let onto = self.surface(wider.grown(1, 1), shape)?;
            self.blur(from, wider, weights, *before, axis, shape)?;
            self.release(from);
            from = onto;
            area = wider;
        }
        Ok((from, area))
    }

    /// One pass of a blur: `from` along one axis onto `area` of the
    /// surface being drawn on, with these weights, of which `before` come
    /// before the sample itself.
    unsafe fn blur(
        &mut self,
        from: Surface,
        area: Area,
        weights: &[f32],
        before: usize,
        axis: (i32, i32),
        shape: bool,
    ) -> Result<(), GlError> {
        if area.is_empty() {
            return Ok(());
        }
        // Every sample is taken at the middle of a texel. Taking two
        // neighbours as one, between the two, would halve the work, but
        // leaves the weights to the chip's interpolation, which on a small
        // chip is too coarse to keep to the reference picture.
        let mut taps: Vec<(f32, f32)> = weights
            .iter()
            .enumerate()
            .map(|(i, w)| (i as f32 - before as f32, *w))
            .collect();
        let size = BLUR_SIZES
            .iter()
            .position(|n| *n >= taps.len())
            .ok_or_else(|| GlError::Unsupported("a blur this wide".to_string()))?;
        taps.resize(BLUR_SIZES[size], (0.0, 0.0));
        let Some(program) = self.blurs[size].as_ref() else {
            return Err(GlError::Unsupported("a blur this wide".to_string()));
        };
        let gl = &self.gl;
        self.overlaps(area);
        self.using(program, from.target.texture, false);
        gl.uniform_2_f32(
            program.uniforms.get("step"),
            axis.0 as f32 / from.target.width as f32,
            axis.1 as f32 / from.target.height as f32,
        );
        gl.uniform_1_f32(program.uniforms.get("shape"), f32::from(u8::from(shape)));
        let offsets: Vec<f32> = taps.iter().map(|t| t.0).collect();
        let weights: Vec<f32> = taps.iter().map(|t| t.1).collect();
        gl.uniform_1_f32_slice(program.uniforms.get("offsets"), &offsets);
        gl.uniform_1_f32_slice(program.uniforms.get("weights"), &weights);
        self.read_surface(program, from, 0, 0);
        self.rect(program, area);
        Ok(())
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        // SAFETY: the context is current, as `new` requires; these are the
        // compositor's own objects.
        unsafe {
            let gl = &self.gl;
            for target in self.free.drain(..) {
                gl.delete_framebuffer(target.framebuffer);
                gl.delete_texture(target.texture);
            }
            for (_, (texture, _)) in self.tiles.drain() {
                gl.delete_texture(texture);
            }
            let blurs = self.blurs.iter().flatten();
            for program in [&self.mask, &self.picture, &self.copy, &self.present]
                .into_iter()
                .chain(blurs)
            {
                gl.delete_program(program.id);
            }
            gl.delete_buffer(self.quad);
        }
    }
}

/// How far a blur spreads, in pixels.
fn reach(sigma: f32) -> i32 {
    let (weights, before) = blur_kernel(sigma);
    before.max(weights.len() - 1 - before) as i32
}

/// Where a tile is on the frame.
fn place(tile: &Tile) -> Area {
    Area {
        x0: tile.x as i32,
        y0: tile.y as i32,
        x1: (tile.x + tile.width) as i32,
        y1: (tile.y + tile.height) as i32,
    }
}

/// The rectangle that holds everything some pieces draw.
fn bounds(nodes: &[Node]) -> Area {
    nodes.iter().fold(EMPTY, |all, node| {
        all.union(match node {
            Node::Mask { tile, .. } | Node::Picture { tile } => place(tile),
            Node::Group { nodes, filters, .. } => {
                filters.iter().fold(bounds(nodes), |area, filter| {
                    if area.is_empty() {
                        return area;
                    }
                    match *filter {
                        PlanFilter::Blur { sigma_x, sigma_y } => {
                            area.grown(reach(sigma_x), reach(sigma_y))
                        }
                        PlanFilter::Shadow {
                            dx,
                            dy,
                            sigma_x,
                            sigma_y,
                            ..
                        } => area.union(area.grown(reach(sigma_x), reach(sigma_y)).moved(dx, dy)),
                    }
                })
            }
        })
    })
}

/// Draws a half-bright picture with a program on a small surface of the
/// given format and reads back the byte it is stored as. `set` gives the
/// program its own uniforms. A program that copies gives 128 on a plain
/// surface, and about 188 on one that keeps what is drawn on it encoded.
unsafe fn drawn_as(
    gl: &glow::Context,
    format: (u32, u32),
    program: &Program,
    set: impl FnOnce(&glow::Context),
) -> Result<u8, GlError> {
    let source = gl.create_texture().map_err(GlError::Gl)?;
    gl.bind_texture(glow::TEXTURE_2D, Some(source));
    gl.tex_image_2d(
        glow::TEXTURE_2D,
        0,
        glow::RGBA as i32,
        1,
        1,
        0,
        glow::RGBA,
        glow::UNSIGNED_BYTE,
        glow::PixelUnpackData::Slice(Some(&[128, 128, 128, 255])),
    );
    sampling(gl, glow::NEAREST);
    let surface = gl.create_texture().map_err(GlError::Gl)?;
    gl.bind_texture(glow::TEXTURE_2D, Some(surface));
    gl.tex_image_2d(
        glow::TEXTURE_2D,
        0,
        format.0 as i32,
        4,
        4,
        0,
        format.1,
        glow::UNSIGNED_BYTE,
        glow::PixelUnpackData::Slice(None),
    );
    sampling(gl, glow::NEAREST);
    let framebuffer = gl.create_framebuffer().map_err(GlError::Gl)?;
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
    gl.framebuffer_texture_2d(
        glow::FRAMEBUFFER,
        glow::COLOR_ATTACHMENT0,
        glow::TEXTURE_2D,
        Some(surface),
        0,
    );
    let complete = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
    let mut pixel = [0u8; 4];
    if complete {
        gl.viewport(0, 0, 4, 4);
        gl.clear_color(0.0, 0.0, 0.0, 0.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.disable(glow::BLEND);
        gl.disable(glow::SCISSOR_TEST);
        gl.disable(glow::DITHER);
        gl.use_program(Some(program.id));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(source));
        gl.uniform_1_i32(program.uniforms.get("tex"), 0);
        gl.uniform_4_f32(program.uniforms.get("dst"), 0.0, 0.0, 4.0, 4.0);
        gl.uniform_2_f32(program.uniforms.get("size"), 4.0, 4.0);
        gl.uniform_2_f32(program.uniforms.get("shift"), 0.0, 0.0);
        gl.uniform_2_f32(program.uniforms.get("scale"), 0.25, 0.25);
        gl.uniform_1_f32(program.uniforms.get("flip"), 1.0);
        set(gl);
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 0, 0);
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        gl.read_pixels(
            1,
            1,
            1,
            1,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(&mut pixel)),
        );
    }
    gl.bind_framebuffer(glow::FRAMEBUFFER, None);
    gl.delete_framebuffer(framebuffer);
    gl.delete_texture(surface);
    gl.delete_texture(source);
    if !complete {
        return Err(GlError::Unsupported("drawing to a texture".to_string()));
    }
    Ok(pixel[0])
}

/// The program that blurs along one axis with `n` samples.
unsafe fn blur_program(gl: &glow::Context, n: usize) -> Result<Program, GlError> {
    program(
        gl,
        &format!(
            "{PRECISION}
            uniform vec2 step;
            uniform float shape;
            uniform float offsets[{n}];
            uniform float weights[{n}];
            void main() {{
                vec2 middle = uv;
                vec4 sum = vec4(0.0);
                for (int i = 0; i < {n}; i++) {{
                    sum += texture2D(tex, middle + step * offsets[i]) * weights[i];
                }}
                gl_FragColor = mix(sum, vec4(0.0, 0.0, 0.0, sum.a), shape);
            }}"
        ),
        &["step", "shape", "offsets", "weights"],
    )
}

/// How the texture bound now is sampled: without repeating, and with
/// `filter` between texels.
unsafe fn sampling(gl: &glow::Context, filter: u32) {
    for (name, value) in [
        (glow::TEXTURE_MIN_FILTER, filter),
        (glow::TEXTURE_MAG_FILTER, filter),
        (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
        (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
    ] {
        gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
    }
}

/// Compiles a program from the shared vertex shader and a fragment shader,
/// and finds its uniforms: the ones every program has and those named.
unsafe fn program(
    gl: &glow::Context,
    fragment: &str,
    named: &[&'static str],
) -> Result<Program, GlError> {
    let id = gl.create_program().map_err(GlError::Gl)?;
    for (kind, source) in [
        (glow::VERTEX_SHADER, VERTEX),
        (glow::FRAGMENT_SHADER, fragment),
    ] {
        let shader = gl.create_shader(kind).map_err(GlError::Gl)?;
        gl.shader_source(shader, source);
        gl.compile_shader(shader);
        if !gl.get_shader_compile_status(shader) {
            return Err(GlError::Gl(gl.get_shader_info_log(shader)));
        }
        gl.attach_shader(id, shader);
        // The program keeps it for as long as it needs it.
        gl.delete_shader(shader);
    }
    gl.bind_attrib_location(id, 0, "pos");
    gl.link_program(id);
    if !gl.get_program_link_status(id) {
        return Err(GlError::Gl(gl.get_program_info_log(id)));
    }
    let uniforms = ["dst", "size", "flip", "tex", "shift", "scale"]
        .iter()
        .chain(named)
        .filter_map(|name| Some((*name, gl.get_uniform_location(id, name)?)))
        .collect();
    Ok(Program { id, uniforms })
}
