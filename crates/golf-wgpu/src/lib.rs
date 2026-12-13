//! Draws GOLF overlays on a graphics chip, through `wgpu`: Vulkan, Metal,
//! Direct3D 12 or OpenGL, whichever the machine has.
//!
//! As with `golf-gl`, the processor shapes text and turns outlines into
//! coverage, and gives the frame as a [`Plan`] of pieces ([`Scene::plan`]);
//! the graphics chip blurs, tints and composites them and converts the
//! result to the display's encoding. That suits a player that puts the
//! picture straight on the screen. Reading the picture back into memory can
//! cost more than drawing it on the processor would have:
//! [`Compositor::pixels`] is for tests.
//!
//! Intermediate pictures here are sixteen-bit floating point, linear and
//! premultiplied, so nearly every sample is the reference renderer's to
//! the bit and the rest are within two code values of it, which is closer
//! than `golf-gl` comes with eight bits a sample. The exception is where
//! one picture the processor drew lies over another: a plan's tiles are
//! eight bits a sample, and the rounding of both can add up to four.
//!
//! A wide blur is the reference renderer's three boxes, each a pass of up
//! to [`MAX_BLUR_SAMPLES`] samples, read two at a time: halfway between
//! two texels a texture gives their mean, exactly.
//!
//! What a plan cannot express (blend modes, outlines, backdrops, corner
//! pins, inline SVG, images, and blurs wider than that takes) arrives in it as
//! pictures the reference renderer drew, so every document is drawn; only
//! how much the chip saves differs. HDR documents are refused.
//!
//! The device and its queue are the caller's, which is whoever owns the
//! window. [`headless`] makes a pair with no window, for tests and
//! benchmarks.

use std::collections::HashMap;
use std::future::Future;
use std::num::NonZeroU64;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use golf_core::Rational;
use golf_render::{
    blur_kernel, blur_passes, Encoding, Node, Pixels, Plan, PlanFilter, PlanOptions, RenderError,
    Scene, Tile,
};

/// The `wgpu` this crate is built with, for making the device with.
pub use wgpu;

/// Why a frame could not be drawn.
#[derive(Debug)]
pub enum WgpuError {
    /// The device cannot do what the compositor needs.
    Unsupported(String),
    /// The document could not be planned.
    Render(RenderError),
    /// The device refused something.
    Device(String),
}

impl std::fmt::Display for WgpuError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            WgpuError::Unsupported(what) => write!(f, "not supported here: {what}"),
            WgpuError::Render(e) => write!(f, "{e}"),
            WgpuError::Device(what) => write!(f, "wgpu: {what}"),
        }
    }
}

impl std::error::Error for WgpuError {}

impl From<RenderError> for WgpuError {
    fn from(e: RenderError) -> Self {
        WgpuError::Render(e)
    }
}

/// Where a frame goes and in what form.
#[derive(Clone, Copy, Debug)]
pub struct Output<'a> {
    /// What to draw on, of the scene's size: a window's texture, or one of
    /// the caller's own. All of it is written, the empty parts included.
    pub view: &'a wgpu::TextureView,
    /// Its format. On an sRGB format, which encodes whatever is written to
    /// it, the bytes still come out in the document's own encoding.
    pub format: wgpu::TextureFormat,
    /// Whether colour is written multiplied by alpha, as a window that is
    /// composited takes it, or straight.
    pub premultiplied: bool,
}

/// The most samples one pass of a blur takes here. A box of the reference
/// renderer's blur is about 1.88 times the blur's sigma wide, so this holds
/// a sigma of some 136 pixels; an item with a wider blur comes as a picture
/// the processor drew, whose own blur costs the same however wide.
pub const MAX_BLUR_SAMPLES: usize = 256;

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

/// A texture to draw on and to read.
struct Target {
    view: wgpu::TextureView,
    /// The texture as something to draw from.
    source: wgpu::BindGroup,
    width: u32,
    height: u32,
    /// Whether it holds a shape, one channel of coverage, and not colours.
    shape: bool,
}

/// A surface to draw on: a target, and the part of the frame it holds. The
/// target's first texel is the area's first pixel; the target may be larger
/// than the area, and holds nothing where nothing was drawn.
#[derive(Clone)]
struct Surface {
    target: Rc<Target>,
    area: Area,
}

/// What a shader does with its texture: `kind` in `shader.wgsl`.
#[derive(Clone, Copy)]
enum Kind {
    Mask = 0,
    MaskAlpha = 1,
    Picture = 2,
    Copy = 3,
    Blur = 4,
    BlurAlpha = 5,
    BlurShape = 6,
    Present = 7,
}

/// What a shader is told about one rectangle: `Draw` in `shader.wgsl`.
#[derive(Clone, Copy)]
struct Draw {
    dst: [f32; 4],
    size: [f32; 2],
    shift: [i32; 2],
    colour: [f32; 4],
    axis: [i32; 2],
    kind: Kind,
    flags: u32,
    taps: u32,
    before: u32,
    first: u32,
}

/// The size of a [`Draw`] as the shader reads it: what is said of every
/// rectangle, then room for a blur's weights.
const DRAW_BYTES: u64 = HEADER_BYTES as u64 + 4 * MAX_BLUR_SAMPLES as u64;
const HEADER_BYTES: usize = 80;

/// One pass of a blur: where its weights are among the frame's weights,
/// how many there are, and how many come before the sample itself.
#[derive(Clone, Copy)]
struct Pass {
    first: u32,
    taps: u32,
    before: u32,
    /// Whether every weight is the same: a box.
    even: bool,
}

/// Something to do to a target. A frame is a list of these, made while the
/// plan is walked and carried out together afterwards: what is drawn on
/// changes often, and each change is a pass of its own to the device.
enum Op {
    /// Empty it.
    Clear(Rc<Target>),
    /// Draw a rectangle on it from a texture, as the [`Draw`] at `offset`
    /// among the frame's says.
    Draw {
        target: Rc<Target>,
        source: wgpu::BindGroup,
        offset: u32,
    },
}

impl Op {
    fn target(&self) -> &Rc<Target> {
        match self {
            Op::Clear(target) | Op::Draw { target, .. } => target,
        }
    }
}

/// How far round the frame anything is drawn, in pixels, where textures
/// are large enough: see [`Compositor::room`].
const MARGIN: u32 = 64;

/// The step a surface's sides are sized to, in pixels: a few sizes are
/// then made and used again, where a moving picture's exact size changes
/// from frame to frame.
const GRID: i32 = 64;

/// How many surfaces are kept to be used again.
const KEPT: usize = 12;

/// The format of a surface of colours, and of one that holds a shape.
const COLOURS: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const SHAPE: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

/// Draws frames of one size on one device.
pub struct Compositor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    max_texture: u32,
    /// How the uniforms are bound, and how a texture to draw from is.
    shared_layout: wgpu::BindGroupLayout,
    source_layout: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    module: wgpu::ShaderModule,
    /// Onto a surface of colours, over what is there; onto a shape.
    over: wgpu::RenderPipeline,
    shape: wgpu::RenderPipeline,
    /// Onto the caller's texture, by its format, made when first needed.
    presents: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    /// Every [`Draw`] of a frame, each at a multiple of `align` and a
    /// blur's with its weights after it, and the buffer as it is bound.
    uniforms: wgpu::Buffer,
    /// How a box of a blur reads two texels at once.
    between: wgpu::Sampler,
    shared: wgpu::BindGroup,
    align: u32,
    /// The frame's size, and how far round it anything is drawn.
    size: (u32, u32),
    margin: u32,
    /// Surfaces free to be drawn on.
    free: Vec<Rc<Target>>,
    /// Tiles as textures to draw from, by key, with the frame each was
    /// last used in.
    tiles: HashMap<u64, (wgpu::BindGroup, u64)>,
    frames: u64,
    encoding: Encoding,
    /// The frame being put together.
    ops: Vec<Op>,
    draws: Vec<u8>,
    /// The weights of the frame's blurs, and the passes of each blur by
    /// its sigma's bits.
    taps: Vec<f32>,
    kernels: HashMap<u32, Rc<Vec<Pass>>>,
}

impl Compositor {
    /// A compositor on a device. Both handles are kept; they are counted
    /// references, so the caller's stay good.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Compositor, WgpuError> {
        let limits = device.limits();
        let align = limits.min_uniform_buffer_offset_alignment.max(16);
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("golf"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                // Texels are read one at a time, at whole positions, but
                // for a box of a blur, which reads between two.
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let shared_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("golf shared"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: NonZeroU64::new(DRAW_BYTES),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("golf source"),
            entries: &[texture(0)],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("golf"),
            bind_group_layouts: &[Some(&shared_layout), Some(&source_layout)],
            immediate_size: 0,
        });
        let over = pipeline(
            &device.clone(),
            &layout,
            &module,
            COLOURS,
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );
        let shape = pipeline(device, &layout, &module, SHAPE, None);
        let uniforms = uniform_buffer(device, 16 * DRAW_BYTES);
        let between = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("golf between"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        let shared = shared_group(device, &shared_layout, &uniforms, &between);

        // The surfaces are of formats a small device may not draw on.
        for format in [COLOURS, SHAPE] {
            target(device, &source_layout, 1, 1, format);
        }
        if let Some(error) = wait(scope.pop()) {
            let said: Vec<String> = wait(module.get_compilation_info())
                .messages
                .iter()
                .map(|m| m.message.clone())
                .collect();
            return Err(WgpuError::Unsupported(format!(
                "what the compositor draws with: {error} {}",
                said.join("; ")
            )));
        }
        Ok(Compositor {
            device: device.clone(),
            queue: queue.clone(),
            max_texture: limits.max_texture_dimension_2d,
            shared_layout,
            source_layout,
            layout,
            module,
            over,
            shape,
            presents: HashMap::new(),
            uniforms,
            between,
            shared,
            align,
            size: (0, 0),
            margin: 0,
            free: Vec::new(),
            tiles: HashMap::new(),
            frames: 0,
            encoding: Encoding::Srgb,
            ops: Vec::new(),
            draws: Vec::new(),
            taps: Vec::new(),
            kernels: HashMap::new(),
        })
    }

    /// The graphics chip and how it is reached, as the device names them.
    pub fn describe(&self) -> String {
        let info = self.device.adapter_info();
        format!("{}, {}", info.name, info.backend)
    }

    /// The device, for the caller to make its own textures with.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Draws the frame of `scene` with this presentation timestamp. The
    /// commands are handed to the device before this returns; the device
    /// carries them out in its own time.
    pub fn draw(&mut self, scene: &Scene, pts: Rational, output: &Output) -> Result<(), WgpuError> {
        self.resize(scene.width(), scene.height())?;
        self.encoding = scene.colour_space().encoding;
        let options = PlanOptions {
            max_blur_samples: MAX_BLUR_SAMPLES,
        };
        let plan = scene.plan(pts, &options)?;
        self.frames += 1;
        self.carry_out(&plan, output);
        Ok(())
    }

    /// Draws a frame and reads it back: four bytes a pixel, red, green,
    /// blue and alpha, top row first, as [`golf_render::Surface::to_rgba`]
    /// gives it with `premultiplied` false. Slow: see the crate's notes.
    pub fn pixels(
        &mut self,
        scene: &Scene,
        pts: Rational,
        premultiplied: bool,
    ) -> Result<Vec<u8>, WgpuError> {
        self.read_back(scene, pts, wgpu::TextureFormat::Rgba8Unorm, premultiplied)
    }

    /// Draws a frame on a texture of a format with four bytes a pixel and
    /// reads the bytes back.
    fn read_back(
        &mut self,
        scene: &Scene,
        pts: Rational,
        format: wgpu::TextureFormat,
        premultiplied: bool,
    ) -> Result<Vec<u8>, WgpuError> {
        let (width, height) = (scene.width(), scene.height());
        self.resize(width, height)?;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("golf read back"),
            size: extent(width, height),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let output = Output {
            view: &view,
            format,
            premultiplied,
        };
        self.draw(scene, pts, &output)?;

        // A row in a buffer starts at a multiple of 256 bytes.
        let row = width as usize * 4;
        let padded = row.div_ceil(256) * 256;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("golf read back"),
            size: (padded * height as usize) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded as u32),
                    rows_per_image: None,
                },
            },
            extent(width, height),
        );
        self.queue.submit([encoder.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |_| {});
        self.finish()?;
        let mapped = buffer
            .get_mapped_range(..)
            .map_err(|e| WgpuError::Device(e.to_string()))?;
        let mut pixels = Vec::with_capacity(row * height as usize);
        for line in mapped.chunks_exact(padded) {
            pixels.extend_from_slice(&line[..row]);
        }
        Ok(pixels)
    }

    /// Waits until everything drawn so far is finished, for timing and for
    /// reading back.
    pub fn finish(&self) -> Result<(), WgpuError> {
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map(|_| ())
            .map_err(|e| WgpuError::Device(e.to_string()))
    }

    /// Sets the frame's size.
    fn resize(&mut self, width: u32, height: u32) -> Result<(), WgpuError> {
        if width == 0 || height == 0 || width.max(height) > self.max_texture {
            return Err(WgpuError::Unsupported(format!(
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

    /// An empty surface that holds `area` of the frame.
    ///
    /// A surface is only as large as what it holds, to the next step of
    /// `GRID`. A chip that draws in tiles works through every tile of a
    /// surface each time the surface is drawn on, however little is drawn,
    /// so a surface the size of the frame for a line of text would cost
    /// more than the line does.
    ///
    /// A surface holds colours, linear and premultiplied. A `shape` one
    /// holds one channel: the shape of a shadow, which is coverage and no
    /// colour, and an eighth of the memory for a blur to read through.
    fn surface(&mut self, area: Area, shape: bool) -> Surface {
        let m = self.margin as i32;
        let area = area.intersect(self.visible().grown(m, m));
        let most = self.max_texture as i32;
        let step = |n: i32| ((n.max(1) + GRID - 1) / GRID * GRID).min(most) as u32;
        let (width, height) = (step(area.x1 - area.x0), step(area.y1 - area.y0));
        let kept = self
            .free
            .iter()
            .position(|t| (t.width, t.height, t.shape) == (width, height, shape));
        let target = match kept {
            Some(i) => self.free.swap_remove(i),
            None => {
                let format = if shape { SHAPE } else { COLOURS };
                Rc::new(target(
                    &self.device,
                    &self.source_layout,
                    width,
                    height,
                    format,
                ))
            }
        };
        // The whole of it, which a chip does without touching a pixel.
        self.ops.push(Op::Clear(target.clone()));
        Surface { target, area }
    }

    /// Hands a surface back to be used again. Only a few are kept: sizes
    /// that are no longer asked for would otherwise pile up.
    fn release(&mut self, surface: Surface) {
        self.free.push(surface.target);
        if self.free.len() > KEPT {
            self.free.remove(0);
        }
    }

    /// Draws `area` of the frame on a surface from a texture whose first
    /// texel is the frame pixel `first`.
    fn rect(
        &mut self,
        onto: &Surface,
        area: Area,
        source: &wgpu::BindGroup,
        first: (i32, i32),
        mut draw: Draw,
    ) {
        if area.is_empty() {
            return;
        }
        draw.dst = [
            (area.x0 - onto.area.x0) as f32,
            (area.y0 - onto.area.y0) as f32,
            (area.x1 - area.x0) as f32,
            (area.y1 - area.y0) as f32,
        ];
        draw.size = [onto.target.width as f32, onto.target.height as f32];
        draw.shift = [onto.area.x0 - first.0, onto.area.y0 - first.1];
        let offset = self.note(&draw);
        self.ops.push(Op::Draw {
            target: onto.target.clone(),
            source: source.clone(),
            offset,
        });
    }

    /// Draws `area` of the frame on a surface from another surface where
    /// that is, or `moved` pixels on from there.
    fn draw_surface(
        &mut self,
        onto: &Surface,
        area: Area,
        from: &Surface,
        moved: (i32, i32),
        draw: Draw,
    ) {
        let first = (from.area.x0 + moved.0, from.area.y0 + moved.1);
        let source = from.target.source.clone();
        self.rect(onto, area, &source, first, draw);
    }

    /// Draws a tile on a surface where the tile is.
    fn draw_tile(&mut self, onto: &Surface, tile: &Tile, draw: Draw) {
        let source = self.tile(tile);
        let first = (tile.x as i32, tile.y as i32);
        self.rect(onto, place(tile), &source, first, draw);
    }

    /// Adds a [`Draw`] to the frame's and says where it is among them.
    fn note(&mut self, draw: &Draw) -> u32 {
        let offset = self.draws.len();
        let floats = |values: &[f32]| values.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let ints = |values: &[i32]| values.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let words = |values: &[u32]| values.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let parts: [Vec<u8>; 6] = [
            floats(&draw.dst),
            floats(&draw.size),
            ints(&draw.shift),
            floats(&draw.colour),
            ints(&draw.axis),
            words(&[draw.kind as u32, draw.flags, draw.taps, draw.before]),
        ];
        for part in parts {
            self.draws.extend_from_slice(&part);
        }
        self.draws.resize(offset + HEADER_BYTES, 0);
        let first = draw.first as usize;
        for weight in &self.taps[first..first + draw.taps as usize] {
            self.draws.extend_from_slice(&weight.to_ne_bytes());
        }
        let align = self.align as usize;
        self.draws
            .resize(self.draws.len().div_ceil(align) * align, 0);
        offset as u32
    }

    /// A [`Draw`] of this kind with nothing else said.
    fn kind(&self, kind: Kind) -> Draw {
        Draw {
            dst: [0.0; 4],
            size: [0.0; 2],
            shift: [0; 2],
            colour: [0.0; 4],
            axis: [0; 2],
            kind,
            flags: u32::from(!matches!(self.encoding, Encoding::Srgb)),
            taps: 0,
            before: 0,
            first: 0,
        }
    }

    fn carry_out(&mut self, plan: &Plan, output: &Output) {
        self.ops.clear();
        self.draws.clear();
        self.taps.clear();
        self.kernels.clear();

        // Everything is composited on one surface, linear and
        // premultiplied, that holds no more of the frame than is drawn on.
        let shown = bounds(&plan.nodes).intersect(self.visible());
        let frame = (!shown.is_empty()).then(|| {
            let frame = self.surface(shown, false);
            self.nodes(&plan.nodes, &frame);
            frame
        });

        // The screen takes it encoded.
        let present = frame.as_ref().map(|frame| {
            let mut draw = self.kind(Kind::Present);
            draw.flags |= u32::from(output.premultiplied) << 1;
            draw.flags |= u32::from(output.format.remove_srgb_suffix() != output.format) << 2;
            draw.dst = [
                shown.x0 as f32,
                shown.y0 as f32,
                (shown.x1 - shown.x0) as f32,
                (shown.y1 - shown.y0) as f32,
            ];
            draw.size = [self.size.0 as f32, self.size.1 as f32];
            draw.shift = [-frame.area.x0, -frame.area.y0];
            (self.note(&draw), frame.target.source.clone())
        });
        if !self.presents.contains_key(&output.format) {
            let made = pipeline(
                &self.device,
                &self.layout,
                &self.module,
                output.format,
                None,
            );
            self.presents.insert(output.format, made);
        }

        self.upload();
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        // Whatever is done to one target one after another is one pass.
        let mut ops = &self.ops[..];
        while let Some(first) = ops.first() {
            let target = first.target();
            let run = 1 + ops[1..]
                .iter()
                .take_while(|op| matches!(op, Op::Draw { target: t, .. } if Rc::ptr_eq(t, target)))
                .count();
            let load = match first {
                Op::Clear(_) => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                Op::Draw { .. } => wgpu::LoadOp::Load,
            };
            let mut pass = begin(&mut encoder, &target.view, load);
            pass.set_pipeline(if target.shape {
                &self.shape
            } else {
                &self.over
            });
            for op in &ops[..run] {
                if let Op::Draw { source, offset, .. } = op {
                    pass.set_bind_group(0, &self.shared, &[*offset]);
                    pass.set_bind_group(1, source, &[]);
                    pass.draw(0..4, 0..1);
                }
            }
            drop(pass);
            ops = &ops[run..];
        }
        {
            let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
            let mut pass = begin(&mut encoder, output.view, clear);
            if let Some((offset, source)) = &present {
                pass.set_pipeline(&self.presents[&output.format]);
                pass.set_bind_group(0, &self.shared, &[*offset]);
                pass.set_bind_group(1, source, &[]);
                pass.draw(0..4, 0..1);
            }
        }
        self.queue.submit([encoder.finish()]);
        self.ops.clear();
        if let Some(frame) = frame {
            self.release(frame);
        }

        // Textures of tiles this frame did not use.
        let now = self.frames;
        self.tiles.retain(|_, (_, used)| *used == now);
    }

    /// Gives the device the frame's [`Draw`]s, in a larger buffer than
    /// last frame's if they have outgrown that. The shader is bound to a
    /// whole [`Draw`] wherever it reads, so there is one's room past the
    /// last.
    fn upload(&mut self) {
        let needed = self.draws.len() as u64 + DRAW_BYTES;
        if needed > self.uniforms.size() {
            self.uniforms = uniform_buffer(&self.device, needed.next_power_of_two());
            self.shared = shared_group(
                &self.device,
                &self.shared_layout,
                &self.uniforms,
                &self.between,
            );
        }
        self.queue.write_buffer(&self.uniforms, 0, &self.draws);
    }

    /// A tile as a texture to draw from, made on first use.
    fn tile(&mut self, tile: &Tile) -> wgpu::BindGroup {
        let now = self.frames;
        if let Some((source, used)) = self.tiles.get_mut(&tile.key) {
            *used = now;
            return source.clone();
        }
        let (format, bytes, each) = match &tile.pixels {
            Pixels::Coverage(bytes) => (wgpu::TextureFormat::R8Unorm, bytes, 1),
            Pixels::Rgba(bytes) => (wgpu::TextureFormat::Rgba8Unorm, bytes, 4),
        };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("golf tile"),
            size: extent(tile.width, tile.height),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        write(&self.queue, &texture, bytes, tile.width, tile.height, each);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let source = source_group(&self.device, &self.source_layout, &view);
        self.tiles.insert(tile.key, (source.clone(), now));
        source
    }

    /// Draws pieces, in order, over what `onto` holds.
    fn nodes(&mut self, nodes: &[Node], onto: &Surface) {
        for node in nodes {
            match node {
                Node::Mask { tile, colour } => self.mask(tile, *colour, onto),
                Node::Picture { tile } => {
                    let draw = self.kind(Kind::Picture);
                    self.draw_tile(onto, tile, draw);
                }
                Node::Group {
                    nodes,
                    filters,
                    opacity,
                } => {
                    // One shape with an opacity and nothing else is the
                    // shape in a fainter colour.
                    if let ([Node::Mask { tile, colour }], []) = (&nodes[..], &filters[..]) {
                        self.mask(tile, colour.map(|c| c * opacity), onto);
                    } else {
                        self.group(nodes, filters, *opacity, onto);
                    }
                }
            }
        }
    }

    fn mask(&mut self, tile: &Tile, colour: [f32; 4], onto: &Surface) {
        let mut draw = self.kind(Kind::Mask);
        draw.colour = colour;
        self.draw_tile(onto, tile, draw);
    }

    /// A copy of a surface, at an opacity.
    fn copy(&mut self, onto: &Surface, area: Area, from: &Surface, opacity: f32) {
        let mut draw = self.kind(Kind::Copy);
        draw.colour = [0.0, 0.0, 0.0, opacity];
        self.draw_surface(onto, area, from, (0, 0), draw);
    }

    /// Draws pieces on a surface of their own, filters that, and
    /// composites it over what `onto` holds.
    ///
    /// Every surface made here holds a pixel more each way than is drawn
    /// on it. A blur reads past what it writes, and a read past the edge
    /// of a surface gives the edge, which is then nothing.
    fn group(&mut self, nodes: &[Node], filters: &[PlanFilter], opacity: f32, onto: &Surface) {
        let room = self.room();
        let mut area = bounds(nodes).intersect(room);
        if area.is_empty() {
            return;
        }
        let mut own = self.surface(area.grown(1, 1), false);
        self.nodes(nodes, &own);

        for (n, filter) in filters.iter().enumerate() {
            match *filter {
                PlanFilter::Blur { sigma_x, sigma_y } => {
                    (own, area) = self.blurred(own, area, sigma_x, (1, 0), false);
                    (own, area) = self.blurred(own, area, sigma_y, (0, 1), false);
                }
                PlanFilter::Shadow {
                    dx,
                    dy,
                    sigma_x,
                    sigma_y,
                    colour,
                } => {
                    // The picture's alpha, blurred across and then down.
                    // The picture itself is still wanted, to go over it.
                    let (across, wider) = self.blurred(own.clone(), area, sigma_x, (1, 0), true);
                    let (shape, soft) = self.blurred(across, wider, sigma_y, (0, 1), true);

                    // Where the shadow lands.
                    let lands = soft.moved(dx, dy).intersect(room);
                    // The last filter of a group that is composited whole
                    // goes straight under the group where the group is
                    // going. Otherwise the two are put together first.
                    let last = n + 1 == filters.len() && opacity >= 1.0;
                    let under = if last {
                        onto.clone()
                    } else {
                        self.surface(area.union(lands).grown(1, 1), false)
                    };
                    // A blur of no width leaves the picture as the shape.
                    let mut draw = self.kind(if shape.target.shape {
                        Kind::Mask
                    } else {
                        Kind::MaskAlpha
                    });
                    draw.colour = colour;
                    self.draw_surface(&under, lands, &shape, (dx, dy), draw);
                    if shape.target.shape {
                        self.release(shape);
                    }
                    self.copy(&under, area, &own, 1.0);
                    self.release(own);
                    if last {
                        return;
                    }
                    own = under;
                    area = area.union(lands);
                }
            }
        }

        self.copy(onto, area, &own, opacity);
        self.release(own);
    }

    /// Blurs a surface, which holds `area`, along one axis, and gives the
    /// surface the result is on and the area that holds.
    ///
    /// With `shape` only alpha is blurred, onto a surface that holds a
    /// shape, and the surface given is left with its holder: it is the
    /// picture the shadow goes under. Otherwise the surface given is handed
    /// back.
    fn blurred(
        &mut self,
        mut from: Surface,
        mut area: Area,
        sigma: f32,
        axis: (i32, i32),
        shape: bool,
    ) -> (Surface, Area) {
        let room = self.room();
        let passes = self.passes(sigma);
        for pass in passes.iter() {
            let reach = pass.before.max(pass.taps - 1 - pass.before) as i32;
            let wider = area.grown(reach * axis.0, reach * axis.1).intersect(room);
            let onto = self.surface(wider.grown(1, 1), shape);
            let mut draw = self.kind(match (shape, from.target.shape) {
                (false, _) => Kind::Blur,
                (true, false) => Kind::BlurAlpha,
                (true, true) => Kind::BlurShape,
            });
            draw.axis = [axis.0, axis.1];
            (draw.taps, draw.before, draw.first) = (pass.taps, pass.before, pass.first);
            draw.flags |= u32::from(pass.even) << 3;
            self.draw_surface(&onto, wider, &from, (0, 0), draw);
            if !shape || from.target.shape {
                self.release(from);
            }
            from = onto;
            area = wider;
        }
        (from, area)
    }

    /// The passes of a blur, with their weights among the frame's.
    ///
    /// A wide blur is three boxes one after another, and is left as three
    /// passes: every weight of a box is the same, so a box is had for half
    /// as many reads as it has samples, which three boxes run together are
    /// not. So the passes asked for are the shortest that there are.
    fn passes(&mut self, sigma: f32) -> Rc<Vec<Pass>> {
        if let Some(passes) = self.kernels.get(&sigma.to_bits()) {
            return passes.clone();
        }
        // The plan gives no blur wider than was asked for.
        let (mut least, mut most) = (1, MAX_BLUR_SAMPLES);
        while least < most {
            let middle = (least + most) / 2;
            if blur_passes(sigma, middle).is_some() {
                most = middle;
            } else {
                least = middle + 1;
            }
        }
        let passes = blur_passes(sigma, most).unwrap_or_default();
        let passes: Vec<Pass> = passes
            .iter()
            .map(|(weights, before)| {
                let first = self.taps.len() as u32;
                self.taps.extend_from_slice(weights);
                Pass {
                    first,
                    taps: weights.len() as u32,
                    before: *before as u32,
                    even: weights.len() > 1 && weights.iter().all(|w| *w == weights[0]),
                }
            })
            .collect();
        let passes = Rc::new(passes);
        self.kernels.insert(sigma.to_bits(), passes.clone());
        passes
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

fn extent(width: u32, height: u32) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    }
}

/// Fills a texture with rows of `width` texels of `each` bytes.
fn write(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    bytes: &[u8],
    width: u32,
    height: u32,
    each: u32,
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * each),
            rows_per_image: None,
        },
        extent(width, height),
    );
}

/// Starts a pass that draws on one texture.
fn begin<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("golf"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// The shader as it draws on one format: over what is there, or in place
/// of it.
fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("golf"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vertex"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some("fragment"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// A texture to draw on and to draw from.
fn target(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> Target {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("golf surface"),
        size: extent(width, height),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let source = source_group(device, layout, &view);
    Target {
        view,
        source,
        width,
        height,
        shape: format == SHAPE,
    }
}

fn source_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("golf source"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(view),
        }],
    })
}

fn uniform_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("golf draws"),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn shared_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniforms: &wgpu::Buffer,
    between: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("golf shared"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: uniforms,
                    offset: 0,
                    size: NonZeroU64::new(DRAW_BYTES),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(between),
            },
        ],
    })
}

/// A device with no window, and its queue: the machine's graphics chip, or
/// a software one where it has none that `wgpu` reaches. `WGPU_BACKEND` and
/// `WGPU_ADAPTER_NAME` choose among several, as `wgpu` reads them.
pub fn headless() -> Result<(wgpu::Device, wgpu::Queue), WgpuError> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = wait(wgpu::util::initialize_adapter_from_env_or_default(
        &instance, None,
    ))
    .map_err(|e| WgpuError::Unsupported(format!("a graphics device: {e}")))?;
    // Frames as large as the device takes, and otherwise no more than
    // every device has.
    let limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
    wait(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("golf"),
        required_limits: limits,
        ..wgpu::DeviceDescriptor::default()
    }))
    .map_err(|e| WgpuError::Unsupported(format!("a graphics device: {e}")))
}

/// Waits for something `wgpu` does in its own time. Away from the web it
/// has the answer at once, so there is nothing to sleep on.
fn wait<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        std::thread::yield_now();
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use golf_render::SceneOptions;

    use super::*;

    /// Every way of writing a frame gives the same picture: straight or
    /// multiplied by alpha, and on a texture that encodes what is written
    /// to it or one that does not.
    #[test]
    fn every_form_of_output_is_the_same_picture() {
        // A machine with no device, a build machine say, tests nothing;
        // a device the compositor cannot use is a failure.
        let Ok((device, queue)) = headless().map_err(|e| eprintln!("{e}; not tested")) else {
            return;
        };
        let mut compositor = Compositor::new(&device, &queue).unwrap();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        // One document for each of the two curves.
        for name in ["live-score.gol", "workshop-vlog.gol"] {
            let source = std::fs::read_to_string(dir.join(name)).unwrap();
            let doc = golf_core::parse(&source).unwrap();
            let options = SceneOptions {
                width: 640,
                height: 360,
                lang: None,
            };
            let scene = Scene::new(&doc, &options, &|src| std::fs::read(dir.join(src))).unwrap();
            let pts = Rational::new(3, 1).unwrap();
            let plain = wgpu::TextureFormat::Rgba8Unorm;
            let encoding = wgpu::TextureFormat::Rgba8UnormSrgb;
            let straight = compositor.read_back(&scene, pts, plain, false).unwrap();
            assert!(straight.chunks_exact(4).any(|p| p[3] > 0 && p[3] < 255));
            let near = |a: u8, b: u8| a.abs_diff(b) <= 1;

            let encoded = compositor.read_back(&scene, pts, encoding, false).unwrap();
            let same = straight.iter().zip(&encoded).all(|(a, b)| near(*a, *b));
            assert!(same, "{name}: straight, on an sRGB texture");

            let times =
                |p: &[u8], c: usize| ((u32::from(p[c]) * u32::from(p[3]) + 127) / 255) as u8;
            for format in [plain, encoding] {
                let multiplied = compositor.read_back(&scene, pts, format, true).unwrap();
                let odd = straight
                    .chunks_exact(4)
                    .zip(multiplied.chunks_exact(4))
                    .find(|(s, m)| {
                        // Alpha may round either way, and colour with it.
                        !near(s[3], m[3]) || (0..3).any(|c| times(s, c).abs_diff(m[c]) > 2)
                    });
                assert_eq!(odd, None, "{name}: multiplied by alpha, {format:?}");
            }
        }
    }
}
