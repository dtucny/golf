//! A frame buffer in linear light with premultiplied alpha, and the
//! operations the renderer composites with.

use tiny_skia::{FillRule, Mask, Path, Transform};

use crate::colour::ColourSpace;
use crate::image::Image;

/// A rectangle of pixels, half-open: `x0..x1` by `y0..y1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Bounds {
    /// The rectangle grown by `rx` and `ry` on each side, kept within a
    /// surface of the given size.
    fn grown(self, rx: u32, ry: u32, width: u32, height: u32) -> Bounds {
        Bounds {
            x0: self.x0.saturating_sub(rx),
            y0: self.y0.saturating_sub(ry),
            x1: (self.x1 + rx).min(width),
            y1: (self.y1 + ry).min(height),
        }
    }

    fn union(self, other: Bounds) -> Bounds {
        Bounds {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }
}

/// An RGBA image in linear light with premultiplied alpha, 32-bit float per
/// channel. All compositing happens here; conversion to and from the
/// display's transfer function happens only at the edges.
#[derive(Clone, Debug)]
pub struct Surface {
    width: u32,
    height: u32,
    px: Vec<[f32; 4]>,
    /// The smallest rectangle known to contain every non-transparent pixel.
    dirty: Option<Bounds>,
}

/// How wide a frame's samples are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    /// One byte a sample.
    Eight,
    /// Two bytes a sample, little-endian.
    Sixteen,
}

impl Depth {
    /// Bytes in one sample.
    pub fn bytes(self) -> usize {
        match self {
            Depth::Eight => 1,
            Depth::Sixteen => 2,
        }
    }

    fn max(self) -> f32 {
        match self {
            Depth::Eight => 255.0,
            Depth::Sixteen => 65535.0,
        }
    }

    fn get(self, frame: &[u8], sample: usize) -> usize {
        match self {
            Depth::Eight => usize::from(frame[sample]),
            Depth::Sixteen => usize::from(u16::from_le_bytes([
                frame[sample * 2],
                frame[sample * 2 + 1],
            ])),
        }
    }

    fn put(self, frame: &mut [u8], sample: usize, value: f32) {
        let v = value * self.max() + 0.5;
        match self {
            Depth::Eight => frame[sample] = v as u8,
            Depth::Sixteen => {
                frame[sample * 2..sample * 2 + 2].copy_from_slice(&(v as u16).to_le_bytes());
            }
        }
    }

    /// Every sample value decoded to linear light.
    fn table(self, space: ColourSpace) -> Vec<f32> {
        let max = self.max();
        (0..=max as u32)
            .map(|i| space.decode(i as f32 / max))
            .collect()
    }
}

/// How a layer combines with what is beneath it. The separable modes follow
/// the W3C Compositing and Blending definitions, applied to linear light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    /// Sum of source and backdrop.
    Add,
}

impl BlendMode {
    pub fn parse(s: &str) -> Option<BlendMode> {
        Some(match s.trim() {
            "normal" => BlendMode::Normal,
            "multiply" => BlendMode::Multiply,
            "screen" => BlendMode::Screen,
            "overlay" => BlendMode::Overlay,
            "darken" => BlendMode::Darken,
            "lighten" => BlendMode::Lighten,
            "add" => BlendMode::Add,
            _ => return None,
        })
    }

    /// The blend function on straight colour: backdrop then source. A
    /// backdrop brighter than graphics white (HDR video) passes through
    /// `screen` and `overlay` unchanged instead of being clipped.
    fn mix(self, cb: f32, cs: f32) -> f32 {
        match self {
            BlendMode::Normal | BlendMode::Add => cs,
            BlendMode::Multiply => cb * cs,
            BlendMode::Screen => cb + cs - cb.min(1.0) * cs,
            BlendMode::Overlay => {
                if cb <= 0.5 {
                    2.0 * cb * cs
                } else if cb <= 1.0 {
                    1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
                } else {
                    cb
                }
            }
            BlendMode::Darken => cb.min(cs),
            BlendMode::Lighten => cb.max(cs),
        }
    }

    /// Composites premultiplied `s` onto premultiplied `b`.
    fn composite(self, s: [f32; 4], b: [f32; 4]) -> [f32; 4] {
        let (sa, ba) = (s[3], b[3]);
        match self {
            BlendMode::Normal => {
                let inv = 1.0 - sa;
                [0, 1, 2, 3].map(|i| s[i] + b[i] * inv)
            }
            BlendMode::Add => [s[0] + b[0], s[1] + b[1], s[2] + b[2], (sa + ba).min(1.0)],
            _ => {
                let mut out = [0.0; 4];
                for i in 0..3 {
                    let mixed = if sa > 0.0 && ba > 0.0 {
                        sa * ba * self.mix(b[i] / ba, s[i] / sa)
                    } else {
                        0.0
                    };
                    out[i] = s[i] * (1.0 - ba) + b[i] * (1.0 - sa) + mixed;
                }
                out[3] = sa + ba - sa * ba;
                out
            }
        }
    }
}

/// What a shape is painted with.
pub(crate) enum Paint<'a> {
    /// One premultiplied linear colour.
    Solid([f32; 4]),
    /// A premultiplied linear colour for each pixel, given its centre.
    Shader(&'a dyn Fn(f32, f32) -> [f32; 4]),
}

/// What a mask surface contributes.
#[derive(Clone, Copy)]
pub(crate) enum MaskKind {
    Alpha,
    /// Luminance of the encoded colour times alpha, as SVG masks work.
    Luminance(ColourSpace),
}

impl Surface {
    /// A fully transparent surface.
    pub fn new(width: u32, height: u32) -> Surface {
        Surface {
            width,
            height,
            px: vec![[0.0; 4]; width as usize * height as usize],
            dirty: None,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The rectangle that contains everything drawn so far, or `None` when
    /// the surface is still fully transparent.
    pub fn dirty(&self) -> Option<Bounds> {
        self.dirty
    }

    /// One pixel as premultiplied linear RGBA.
    pub fn pixel(&self, x: u32, y: u32) -> [f32; 4] {
        self.px[(y * self.width + x) as usize]
    }

    /// Makes the surface fully transparent again. Only the part that was
    /// drawn on is touched, so reusing a surface costs far less than making
    /// a new one.
    pub fn clear(&mut self) {
        let Some(b) = self.dirty.take() else { return };
        let stride = self.width as usize;
        for y in b.y0 as usize..b.y1 as usize {
            self.px[y * stride + b.x0 as usize..y * stride + b.x1 as usize].fill([0.0; 4]);
        }
    }

    /// Copies the drawn-on part of the surface into `out`, row by row, and
    /// returns its rectangle; `None`, with `out` empty, when nothing is drawn.
    pub(crate) fn copy_dirty(&self, out: &mut Vec<[f32; 4]>) -> Option<Bounds> {
        out.clear();
        let b = self.dirty?;
        let stride = self.width as usize;
        for y in b.y0 as usize..b.y1 as usize {
            out.extend_from_slice(&self.px[y * stride + b.x0 as usize..y * stride + b.x1 as usize]);
        }
        Some(b)
    }

    /// Composites pixels copied by [`Surface::copy_dirty`] from a surface of
    /// this size, exactly as [`Surface::blend`] would composite that surface.
    pub(crate) fn blend_copy(&mut self, b: Bounds, px: &[[f32; 4]], opacity: f32, mode: BlendMode) {
        let (w, stride) = ((b.x1 - b.x0) as usize, self.width as usize);
        if w == 0 || opacity <= 0.0 {
            return;
        }
        for (row, src) in px.chunks_exact(w).enumerate() {
            let start = (b.y0 as usize + row) * stride + b.x0 as usize;
            for (d, s) in self.px[start..start + w].iter_mut().zip(src) {
                if s[3] == 0.0 {
                    continue;
                }
                if mode == BlendMode::Normal {
                    let inv = 1.0 - s[3] * opacity;
                    for i in 0..4 {
                        d[i] = s[i] * opacity + d[i] * inv;
                    }
                } else if s[3] > 0.0 {
                    *d = mode.composite(s.map(|v| v * opacity), *d);
                }
            }
        }
        self.mark(b);
    }

    fn mark(&mut self, b: Bounds) {
        if b.x0 < b.x1 && b.y0 < b.y1 {
            self.dirty = Some(self.dirty.map_or(b, |d| d.union(b)));
        }
    }

    /// Paints a solid colour through a coverage mask placed at `(x0, y0)`.
    /// The mask must lie inside the surface.
    pub(crate) fn blend_mask(
        &mut self,
        x0: u32,
        y0: u32,
        mask_width: u32,
        coverage: &[u8],
        paint: &Paint,
    ) {
        if mask_width == 0 || coverage.is_empty() {
            return;
        }
        let mask_height = coverage.len() as u32 / mask_width;
        for (row, line) in coverage.chunks_exact(mask_width as usize).enumerate() {
            let start = ((y0 + row as u32) * self.width + x0) as usize;
            let dst = &mut self.px[start..start + mask_width as usize];
            for (column, (d, &c)) in dst.iter_mut().zip(line).enumerate() {
                if c == 0 {
                    continue;
                }
                let colour = match paint {
                    Paint::Solid(colour) => *colour,
                    Paint::Shader(shader) => shader(
                        (x0 as usize + column) as f32 + 0.5,
                        (y0 as usize + row) as f32 + 0.5,
                    ),
                };
                let k = f32::from(c) / 255.0;
                let inv = 1.0 - colour[3] * k;
                for i in 0..4 {
                    d[i] = colour[i] * k + d[i] * inv;
                }
            }
        }
        self.mark(Bounds {
            x0,
            y0,
            x1: x0 + mask_width,
            y1: y0 + mask_height,
        });
    }

    /// Composites `src` over this surface, scaled by `opacity`. Both must be
    /// the same size.
    pub(crate) fn draw(&mut self, src: &Surface, opacity: f32) {
        self.draw_offset(src, opacity, 0, 0, None);
    }

    /// Composites `src` over this surface, moved by whole pixels. With
    /// `tint`, only the source's alpha is used, coloured with the tint.
    pub(crate) fn draw_offset(
        &mut self,
        src: &Surface,
        opacity: f32,
        dx: i64,
        dy: i64,
        tint: Option<[f32; 4]>,
    ) {
        debug_assert_eq!((self.width, self.height), (src.width, src.height));
        let Some(b) = src.dirty else { return };
        let (w, h) = (i64::from(self.width), i64::from(self.height));
        let x0 = (i64::from(b.x0) + dx).clamp(0, w);
        let x1 = (i64::from(b.x1) + dx).clamp(0, w);
        let y0 = (i64::from(b.y0) + dy).clamp(0, h);
        let y1 = (i64::from(b.y1) + dy).clamp(0, h);
        if x0 >= x1 || y0 >= y1 || opacity <= 0.0 {
            return;
        }
        for y in y0..y1 {
            let s0 = ((y - dy) * w + (x0 - dx)) as usize;
            let d0 = (y * w + x0) as usize;
            let n = (x1 - x0) as usize;
            let src_row = &src.px[s0..s0 + n];
            let dst_row = &mut self.px[d0..d0 + n];
            for (d, s) in dst_row.iter_mut().zip(src_row) {
                if s[3] == 0.0 {
                    continue;
                }
                let s = match tint {
                    Some(t) => [t[0] * s[3], t[1] * s[3], t[2] * s[3], t[3] * s[3]],
                    None => *s,
                };
                let inv = 1.0 - s[3] * opacity;
                for i in 0..4 {
                    d[i] = s[i] * opacity + d[i] * inv;
                }
            }
        }
        self.mark(Bounds {
            x0: x0 as u32,
            y0: y0 as u32,
            x1: x1 as u32,
            y1: y1 as u32,
        });
    }

    /// Fills a path, anti-aliased by coverage.
    pub(crate) fn fill_path(
        &mut self,
        path: &Path,
        transform: Transform,
        paint: &Paint,
        rule: FillRule,
    ) {
        let Some(bounds) = path.bounds().transform(transform) else {
            return;
        };
        let clamp = |v: f32, max: u32| v.clamp(0.0, max as f32) as u32;
        let x0 = clamp(bounds.left().floor() - 1.0, self.width);
        let y0 = clamp(bounds.top().floor() - 1.0, self.height);
        let x1 = clamp(bounds.right().ceil() + 1.0, self.width);
        let y1 = clamp(bounds.bottom().ceil() + 1.0, self.height);
        if x0 >= x1 || y0 >= y1 || matches!(paint, Paint::Solid(c) if c[3] <= 0.0) {
            return;
        }
        let Some(mut mask) = Mask::new(x1 - x0, y1 - y0) else {
            return;
        };
        let shifted = transform.post_translate(-(x0 as f32), -(y0 as f32));
        mask.fill_path(path, rule, true, shifted);
        self.blend_mask(x0, y0, x1 - x0, mask.data(), paint);
    }

    /// A Gaussian blur with the given standard deviations, in pixels.
    pub(crate) fn gaussian_blur(&mut self, sigma_x: f32, sigma_y: f32) {
        let Some(b) = self.dirty else { return };
        let (kx, ky) = (kernel(sigma_x), kernel(sigma_y));
        let out = b.grown(
            (kx.len() / 2) as u32,
            (ky.len() / 2) as u32,
            self.width,
            self.height,
        );
        let (w, h) = ((out.x1 - out.x0) as usize, (out.y1 - out.y0) as usize);
        let stride = self.width as usize;
        let first = out.y0 as usize * stride + out.x0 as usize;

        // Horizontal pass into a scratch buffer, then vertical pass back.
        let mut tmp = vec![[0.0f32; 4]; w * h];
        for y in 0..h {
            let row = &self.px[first + y * stride..first + y * stride + w];
            convolve_row(row, &mut tmp[y * w..(y + 1) * w], &kx);
        }
        let mut acc = vec![[0.0f32; 4]; w];
        for y in 0..h {
            convolve_column(&tmp, w, h, y, &mut acc, &ky);
            self.px[first + y * stride..first + y * stride + w].copy_from_slice(&acc);
        }
        self.mark(out);
    }

    /// Draws the shadow of `src` on this surface, which must be empty and
    /// the same size: the shape of `src`, moved by whole pixels, blurred,
    /// in one premultiplied colour. A shadow has one colour, so only the
    /// shape is blurred, which is a quarter of the work of blurring pixels.
    pub(crate) fn draw_shadow(
        &mut self,
        src: &Surface,
        (dx, dy): (i64, i64),
        tint: [f32; 4],
        sigma_x: f32,
        sigma_y: f32,
    ) {
        debug_assert_eq!((self.width, self.height), (src.width, src.height));
        debug_assert!(self.dirty.is_none());
        let Some(b) = src.dirty else { return };
        let (sw, sh) = (i64::from(self.width), i64::from(self.height));
        let moved = Bounds {
            x0: (i64::from(b.x0) + dx).clamp(0, sw) as u32,
            y0: (i64::from(b.y0) + dy).clamp(0, sh) as u32,
            x1: (i64::from(b.x1) + dx).clamp(0, sw) as u32,
            y1: (i64::from(b.y1) + dy).clamp(0, sh) as u32,
        };
        if moved.x0 >= moved.x1 || moved.y0 >= moved.y1 {
            return;
        }
        let (kx, ky) = (kernel(sigma_x), kernel(sigma_y));
        let out = moved.grown(
            (kx.len() / 2) as u32,
            (ky.len() / 2) as u32,
            self.width,
            self.height,
        );
        let (w, h) = ((out.x1 - out.x0) as usize, (out.y1 - out.y0) as usize);
        let stride = self.width as usize;

        // The shape: the source's alpha where it lands, zero around it.
        let mut shape = vec![0.0f32; w * h];
        for y in moved.y0..moved.y1 {
            let from = ((i64::from(y) - dy) * sw + (i64::from(moved.x0) - dx)) as usize;
            let to = (y - out.y0) as usize * w + (moved.x0 - out.x0) as usize;
            let n = (moved.x1 - moved.x0) as usize;
            for (a, p) in shape[to..to + n].iter_mut().zip(&src.px[from..from + n]) {
                *a = p[3];
            }
        }
        let mut tmp = vec![0.0f32; w * h];
        for y in 0..h {
            convolve_row(
                &shape[y * w..(y + 1) * w],
                &mut tmp[y * w..(y + 1) * w],
                &kx,
            );
        }
        let mut acc = vec![0.0f32; w];
        for y in 0..h {
            convolve_column(&tmp, w, h, y, &mut acc, &ky);
            let start = (out.y0 as usize + y) * stride + out.x0 as usize;
            for (d, a) in self.px[start..start + w].iter_mut().zip(&acc) {
                *d = tint.map(|t| t * a);
            }
        }
        self.mark(out);
    }

    /// Composites `src` onto this surface with a blend mode, scaled by
    /// `opacity`. Both must be the same size.
    pub(crate) fn blend(&mut self, src: &Surface, opacity: f32, mode: BlendMode) {
        if mode == BlendMode::Normal {
            return self.draw(src, opacity);
        }
        debug_assert_eq!((self.width, self.height), (src.width, src.height));
        let Some(b) = src.dirty else { return };
        let stride = self.width as usize;
        for y in b.y0 as usize..b.y1 as usize {
            let row = y * stride + b.x0 as usize..y * stride + b.x1 as usize;
            for (d, s) in self.px[row.clone()].iter_mut().zip(&src.px[row]) {
                if s[3] > 0.0 {
                    *d = mode.composite(s.map(|v| v * opacity), *d);
                }
            }
        }
        self.mark(b);
    }

    /// Scales every pixel by the mask's coverage at the same place. Both
    /// must be the same size.
    pub(crate) fn mask_by(&mut self, mask: &Surface, kind: MaskKind) {
        debug_assert_eq!((self.width, self.height), (mask.width, mask.height));
        let Some(b) = self.dirty else { return };
        let stride = self.width as usize;
        // Masks are mostly runs of one value: remember the last pixel's
        // luminance and skip the transfer function when the next is the same.
        let mut last = ([u32::MAX; 4], 0.0f32);
        for y in b.y0 as usize..b.y1 as usize {
            let row = y * stride + b.x0 as usize..y * stride + b.x1 as usize;
            for (d, m) in self.px[row.clone()].iter_mut().zip(&mask.px[row]) {
                let k = match kind {
                    _ if m[3] <= 0.0 => 0.0,
                    MaskKind::Alpha => m[3],
                    MaskKind::Luminance(space) => {
                        let bits = m.map(f32::to_bits);
                        if bits != last.0 {
                            let rgb = [m[0], m[1], m[2]].map(|v| space.encode(v / m[3]));
                            last = (bits, space.luminance(rgb).clamp(0.0, 1.0) * m[3]);
                        }
                        last.1
                    }
                };
                *d = d.map(|v| v * k);
            }
        }
    }

    /// Draws an image. `transform` maps the image's pixels to this
    /// surface's. Sampling is bilinear, from a level of the image's mip chain
    /// no more than twice the size it is drawn at.
    pub(crate) fn draw_image(&mut self, image: &Image, transform: Transform, opacity: f32) {
        let (iw, ih) = (image.width() as f32, image.height() as f32);
        let (Some(inverse), Some(rect)) = (
            transform.invert(),
            tiny_skia::Rect::from_xywh(0.0, 0.0, iw, ih),
        ) else {
            return;
        };
        let Some(bounds) = rect.transform(transform) else {
            return;
        };
        let clamp = |v: f32, max: u32| v.clamp(0.0, max as f32) as u32;
        let out = Bounds {
            x0: clamp(bounds.left().floor() - 1.0, self.width),
            y0: clamp(bounds.top().floor() - 1.0, self.height),
            x1: clamp(bounds.right().ceil() + 1.0, self.width),
            y1: clamp(bounds.bottom().ceil() + 1.0, self.height),
        };
        if out.x0 >= out.x1 || out.y0 >= out.y1 || opacity <= 0.0 {
            return;
        }
        // Device pixels per image pixel, as an area-preserving average.
        let scale = (transform.sx * transform.sy - transform.kx * transform.ky)
            .abs()
            .sqrt();
        let level = image.level_for(scale);
        let stride = self.width as usize;
        for y in out.y0..out.y1 {
            for x in out.x0..out.x1 {
                let mut p = tiny_skia::Point::from_xy(x as f32 + 0.5, y as f32 + 0.5);
                inverse.map_point(&mut p);
                let s = level.sample(p.x, p.y);
                if s[3] <= 0.0 {
                    continue;
                }
                let d = &mut self.px[y as usize * stride + x as usize];
                let inv = 1.0 - s[3] * opacity;
                for i in 0..4 {
                    d[i] = s[i] * opacity + d[i] * inv;
                }
            }
        }
        self.mark(out);
    }

    /// The image with straight (not premultiplied) alpha, four samples per
    /// pixel, encoded for `space`.
    pub fn to_rgba(&self, space: ColourSpace, depth: Depth) -> Vec<u8> {
        let mut out = Vec::new();
        self.to_rgba_into(space, depth, &mut out, None);
        out
    }

    /// As [`Surface::to_rgba`], into a buffer that is kept from frame to
    /// frame. `stale` is the drawn-on rectangle ([`Surface::dirty`]) of the
    /// frame the buffer holds now: only that part is cleared and only this
    /// frame's drawn-on part is converted, so a frame with a small graphic
    /// costs little whatever the size of the screen. A buffer of the wrong
    /// length is started afresh.
    pub fn to_rgba_into(
        &self,
        space: ColourSpace,
        depth: Depth,
        out: &mut Vec<u8>,
        stale: Option<Bounds>,
    ) {
        let (stride, sample) = (self.width as usize, 4 * depth.bytes());
        if out.len() != self.px.len() * sample {
            out.clear();
            out.resize(self.px.len() * sample, 0);
        } else if let Some(b) = stale {
            for y in b.y0 as usize..b.y1 as usize {
                out[(y * stride + b.x0 as usize) * sample..(y * stride + b.x1 as usize) * sample]
                    .fill(0);
            }
        }
        let Some(b) = self.dirty else { return };
        // Graphics are mostly runs of one colour: remember the last pixel
        // converted and skip the transfer function when the next is the same.
        let mut last = ([u32::MAX; 4], [0.0f32; 4]);
        for y in b.y0 as usize..b.y1 as usize {
            let first = y * stride + b.x0 as usize;
            let row = &self.px[first..y * stride + b.x1 as usize];
            for (i, p) in (first..).zip(row) {
                let a = p[3].clamp(0.0, 1.0);
                if a <= 0.0 {
                    continue;
                }
                let bits = p.map(f32::to_bits);
                if bits != last.0 {
                    let rgb = [p[0], p[1], p[2]].map(|v| space.encode(v / a));
                    last = (bits, [rgb[0], rgb[1], rgb[2], a]);
                }
                for (c, v) in last.1.iter().enumerate() {
                    depth.put(out, i * 4 + c, *v);
                }
            }
        }
    }

    /// [`Surface::to_rgba_into`] for eight-bit samples, which is what a
    /// screen takes, with the transfer function looked up, not computed:
    /// see [`Codes`]. It writes the same bytes.
    pub fn to_rgba8_into(&self, space: ColourSpace, out: &mut Vec<u8>, stale: Option<Bounds>) {
        let stride = self.width as usize;
        if out.len() != self.px.len() * 4 {
            out.clear();
            out.resize(self.px.len() * 4, 0);
        } else if let Some(b) = stale {
            for y in b.y0 as usize..b.y1 as usize {
                out[(y * stride + b.x0 as usize) * 4..(y * stride + b.x1 as usize) * 4].fill(0);
            }
        }
        let Some(b) = self.dirty else { return };
        CODES.with_borrow_mut(|codes| {
            if codes.as_ref().is_none_or(|c| c.space != space) {
                *codes = Some(Codes::new(space));
            }
            let codes = codes.as_ref().expect("just made");
            let mut last = ([u32::MAX; 4], [0u8; 4]);
            for y in b.y0 as usize..b.y1 as usize {
                let row = y * stride + b.x0 as usize..y * stride + b.x1 as usize;
                let bytes = &mut out[row.start * 4..row.end * 4];
                for (p, o) in self.px[row].iter().zip(bytes.chunks_exact_mut(4)) {
                    let a = p[3].clamp(0.0, 1.0);
                    if a <= 0.0 {
                        continue;
                    }
                    let bits = p.map(f32::to_bits);
                    if bits != last.0 {
                        let rgb = [p[0], p[1], p[2]].map(|v| codes.code(v / a));
                        last = (bits, [rgb[0], rgb[1], rgb[2], (a * 255.0 + 0.5) as u8]);
                    }
                    o.copy_from_slice(&last.1);
                }
            }
        });
    }

    /// Composites the surface over an opaque frame encoded for `space`,
    /// three samples per pixel, in linear light. The frame must be the
    /// surface's size.
    pub fn composite_over_rgb(&self, frame: &mut [u8], space: ColourSpace, depth: Depth) {
        assert_eq!(
            frame.len(),
            self.px.len() * 3 * depth.bytes(),
            "frame size mismatch"
        );
        let Some(b) = self.dirty else { return };
        let table = depth.table(space);
        let stride = self.width as usize;
        for y in b.y0 as usize..b.y1 as usize {
            for x in b.x0 as usize..b.x1 as usize {
                let p = self.px[y * stride + x];
                if p[3] <= 0.0 {
                    continue;
                }
                let inv = 1.0 - p[3];
                for (c, v) in p.iter().take(3).enumerate() {
                    let sample = (y * stride + x) * 3 + c;
                    let under = table[depth.get(frame, sample)];
                    depth.put(frame, sample, space.encode(v + under * inv));
                }
            }
        }
    }

    /// An opaque surface holding a frame encoded for `space`, three samples
    /// per pixel: a backdrop to render onto, so that blend modes see the
    /// video. Nothing counts as drawn yet.
    pub fn from_rgb(
        width: u32,
        height: u32,
        frame: &[u8],
        space: ColourSpace,
        depth: Depth,
    ) -> Surface {
        let count = width as usize * height as usize;
        assert_eq!(
            frame.len(),
            count * 3 * depth.bytes(),
            "frame size mismatch"
        );
        let table = depth.table(space);
        let px = (0..count)
            .map(|i| {
                let c = |n| table[depth.get(frame, i * 3 + n)];
                [c(0), c(1), c(2), 1.0]
            })
            .collect();
        Surface {
            width,
            height,
            px,
            dirty: None,
        }
    }

    /// Sets every pixel to one premultiplied linear colour.
    pub fn fill(&mut self, colour: [f32; 4]) {
        self.px.fill(colour);
        self.mark(Bounds {
            x0: 0,
            y0: 0,
            x1: self.width,
            y1: self.height,
        });
    }

    /// Writes the part of the surface drawn on since [`Surface::from_rgb`]
    /// back into the frame.
    pub fn write_rgb(&self, frame: &mut [u8], space: ColourSpace, depth: Depth) {
        assert_eq!(
            frame.len(),
            self.px.len() * 3 * depth.bytes(),
            "frame size mismatch"
        );
        let Some(b) = self.dirty else { return };
        let stride = self.width as usize;
        for y in b.y0 as usize..b.y1 as usize {
            for x in b.x0 as usize..b.x1 as usize {
                let p = self.px[y * stride + x];
                for (c, v) in p.iter().take(3).enumerate() {
                    depth.put(frame, (y * stride + x) * 3 + c, space.encode(*v));
                }
            }
        }
    }
}

thread_local! {
    /// The last [`Codes`] made: a renderer works in one colour space.
    static CODES: std::cell::RefCell<Option<Codes>> = const { std::cell::RefCell::new(None) };
}

/// A colour space's transfer function for eight-bit output, as a table.
///
/// The function itself raises to a power, which is slow to do for every
/// channel of every pixel. Its eight-bit result only changes at 255 places,
/// so the table holds those: for each code above zero, the smallest linear
/// value that reaches it, found by asking the function itself. Looking a
/// value up then gives exactly the code the function would.
///
/// That holds only where the function never steps down as its input goes
/// up. The SDR curves are a single power and do not; the HDR ones, built
/// from several operations, can wobble by a rounding error, so for those
/// there is no table and the function is computed.
struct Codes {
    space: ColourSpace,
    /// `reach[n - 1]` is the smallest linear value whose code is at least `n`.
    reach: Option<[f32; 255]>,
}

impl Codes {
    fn new(space: ColourSpace) -> Codes {
        if space.is_hdr() {
            return Codes { space, reach: None };
        }
        let exact = |linear: f32| (space.encode(linear) * 255.0 + 0.5) as u8;
        // Non-negative floats sort as their bits do, so search the bits.
        // Everything above `top` encodes as it does: the function clips.
        let top = 1.0e9f32.to_bits();
        // A code the function never reaches stays NaN, which nothing reaches.
        let mut reach = [f32::NAN; 255];
        for (n, slot) in reach.iter_mut().enumerate() {
            let code = n as u8 + 1;
            if exact(f32::from_bits(top)) < code {
                continue;
            }
            let (mut low, mut high) = (0u32, top);
            while low < high {
                let middle = low + (high - low) / 2;
                if exact(f32::from_bits(middle)) >= code {
                    high = middle;
                } else {
                    low = middle + 1;
                }
            }
            *slot = f32::from_bits(low);
        }
        Codes {
            space,
            reach: Some(reach),
        }
    }

    /// The eight-bit code of a linear value.
    #[inline]
    fn code(&self, linear: f32) -> u8 {
        // How many codes the value reaches. NaN reaches none, as the
        // function gives it zero.
        match &self.reach {
            Some(reach) => reach.partition_point(|r| *r <= linear) as u8,
            None => (self.space.encode(linear) * 255.0 + 0.5) as u8,
        }
    }
}

/// A normalised Gaussian kernel, three standard deviations to each side.
fn kernel(sigma: f32) -> Vec<f32> {
    if sigma < 0.01 {
        return vec![1.0];
    }
    let radius = (sigma * 3.0).ceil() as i32;
    let mut k: Vec<f32> = (-radius..=radius)
        .map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp())
        .collect();
    let sum: f32 = k.iter().sum();
    k.iter_mut().for_each(|v| *v /= sum);
    k
}

/// What a blur sums: a channel, or a pixel of four.
trait Sample: Copy {
    const ZERO: Self;
    fn add_scaled(&mut self, other: Self, k: f32);
}

impl Sample for f32 {
    const ZERO: f32 = 0.0;
    #[inline]
    fn add_scaled(&mut self, other: f32, k: f32) {
        *self += other * k;
    }
}

impl Sample for [f32; 4] {
    const ZERO: [f32; 4] = [0.0; 4];
    #[inline]
    fn add_scaled(&mut self, other: [f32; 4], k: f32) {
        for c in 0..4 {
            self[c] += other[c] * k;
        }
    }
}

/// Convolves one row with a kernel centred on each sample. Samples beyond
/// the ends of the row count as nothing.
fn convolve_row<T: Sample>(src: &[T], dst: &mut [T], kernel: &[f32]) {
    let (w, r) = (src.len(), kernel.len() / 2);
    for (x, out) in dst.iter_mut().enumerate() {
        // The taps that land inside the row, in kernel order.
        let first = r.saturating_sub(x);
        let last = (kernel.len() - 1).min(w - 1 - x + r);
        let mut acc = T::ZERO;
        let taps = &kernel[first..=last];
        for (s, k) in src[x + first - r..=x + last - r].iter().zip(taps) {
            acc.add_scaled(*s, *k);
        }
        *out = acc;
    }
}

/// Convolves row `y` of a `w` by `h` buffer down its columns into `acc`.
/// Rows above the first and below the last count as nothing. Each sample
/// sums its taps in kernel order, a whole row at a time.
fn convolve_column<T: Sample>(
    src: &[T],
    w: usize,
    h: usize,
    y: usize,
    acc: &mut [T],
    kernel: &[f32],
) {
    let r = kernel.len() / 2;
    acc.fill(T::ZERO);
    for (i, k) in kernel.iter().enumerate() {
        let Some(sy) = (y + i).checked_sub(r).filter(|sy| *sy < h) else {
            continue;
        };
        for (a, s) in acc.iter_mut().zip(&src[sy * w..(sy + 1) * w]) {
            a.add_scaled(*s, *k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRGB: ColourSpace = ColourSpace::SRGB;

    fn solid(c: [u8; 4]) -> Paint<'static> {
        Paint::Solid(SRGB.graphics8(c))
    }

    #[test]
    fn blending_happens_in_linear_light() {
        // Half-covering black with white gives linear 0.5, which encodes to
        // 188 in sRGB; blending the encoded values would give 128.
        let mut s = Surface::new(1, 1);
        s.blend_mask(0, 0, 1, &[255], &solid([0, 0, 0, 255]));
        s.blend_mask(0, 0, 1, &[128], &solid([255, 255, 255, 255]));
        let rgba = s.to_rgba(SRGB, Depth::Eight);
        assert_eq!(rgba[3], 255);
        assert!((i32::from(rgba[0]) - 188).abs() <= 1, "{}", rgba[0]);
    }

    #[test]
    fn compositing_over_video_keeps_untouched_pixels() {
        let mut s = Surface::new(2, 1);
        s.blend_mask(0, 0, 1, &[255], &solid([255, 0, 0, 255]));
        let mut frame = [10, 20, 30, 40, 50, 60];
        s.composite_over_rgb(&mut frame, SRGB, Depth::Eight);
        assert_eq!(frame, [255, 0, 0, 40, 50, 60]);
    }

    #[test]
    fn a_frame_round_trips_through_a_backdrop_surface() {
        for depth in [Depth::Eight, Depth::Sixteen] {
            let original: Vec<u8> = (0..2 * 3 * depth.bytes()).map(|i| (i * 37) as u8).collect();
            let mut s = Surface::from_rgb(2, 1, &original, SRGB, depth);
            assert_eq!(s.dirty(), None);
            // Nothing drawn: nothing written back.
            let mut frame = vec![0u8; original.len()];
            s.write_rgb(&mut frame, SRGB, depth);
            assert!(frame.iter().all(|v| *v == 0));
            // Touch every pixel with a fully transparent paint.
            s.blend_mask(0, 0, 2, &[255, 255], &Paint::Solid([0.0; 4]));
            s.write_rgb(&mut frame, SRGB, depth);
            assert_eq!(frame, original, "{depth:?}");
        }
    }

    #[test]
    fn blend_modes_combine_with_the_backdrop() {
        let grey = SRGB.graphics([0.5, 0.5, 0.5, 1.0]);
        let over = |mode: BlendMode, colour: [f32; 4]| {
            let mut backdrop = Surface::new(1, 1);
            backdrop.blend_mask(0, 0, 1, &[255], &Paint::Solid(grey));
            let mut layer = Surface::new(1, 1);
            layer.blend_mask(0, 0, 1, &[255], &Paint::Solid(colour));
            backdrop.blend(&layer, 1.0, mode);
            backdrop.pixel(0, 0)
        };
        let half = [0.5, 0.5, 0.5, 1.0];
        let g = grey[0];
        assert!((over(BlendMode::Multiply, half)[0] - g * 0.5).abs() < 1e-6);
        assert!((over(BlendMode::Screen, half)[0] - (g + 0.5 - g * 0.5)).abs() < 1e-6);
        assert!((over(BlendMode::Darken, half)[0] - g.min(0.5)).abs() < 1e-6);
        assert!((over(BlendMode::Lighten, half)[0] - g.max(0.5)).abs() < 1e-6);
        assert!((over(BlendMode::Add, half)[0] - (g + 0.5)).abs() < 1e-6);
        assert!((over(BlendMode::Overlay, half)[0] - 2.0 * g * 0.5).abs() < 1e-6);
        // White is the identity for multiply, black for screen.
        assert!((over(BlendMode::Multiply, [1.0; 4])[0] - g).abs() < 1e-6);
        assert!((over(BlendMode::Screen, [0.0, 0.0, 0.0, 1.0])[0] - g).abs() < 1e-6);
        // Over nothing, a blended layer is just itself.
        let mut empty = Surface::new(1, 1);
        let mut layer = Surface::new(1, 1);
        layer.blend_mask(0, 0, 1, &[255], &Paint::Solid(half));
        empty.blend(&layer, 1.0, BlendMode::Multiply);
        assert_eq!(empty.pixel(0, 0), half);
    }

    #[test]
    fn masks_scale_by_alpha_or_luminance() {
        let mut content = Surface::new(2, 1);
        content.blend_mask(0, 0, 2, &[255, 255], &Paint::Solid([1.0; 4]));
        let mut mask = Surface::new(2, 1);
        mask.blend_mask(0, 0, 1, &[255], &solid([0, 0, 0, 255]));
        let mut by_alpha = content.clone();
        by_alpha.mask_by(&mask, MaskKind::Alpha);
        assert_eq!(by_alpha.pixel(0, 0)[3], 1.0);
        assert_eq!(by_alpha.pixel(1, 0)[3], 0.0);
        // Opaque black has alpha but no luminance.
        content.mask_by(&mask, MaskKind::Luminance(SRGB));
        assert_eq!(content.pixel(0, 0)[3], 0.0);
    }

    #[test]
    fn blur_preserves_total_light_and_spreads_it() {
        let mut s = Surface::new(41, 41);
        s.blend_mask(20, 20, 1, &[255], &Paint::Solid([1.0; 4]));
        s.gaussian_blur(3.0, 3.0);
        let total: f32 = (0..41)
            .flat_map(|y| (0..41).map(move |x| (x, y)))
            .map(|(x, y)| s.pixel(x, y)[3])
            .sum();
        assert!((total - 1.0).abs() < 1e-3, "{total}");
        assert!(s.pixel(20, 20)[3] < 0.05);
        assert!(s.pixel(23, 20)[3] > 0.0);
        assert_eq!(s.pixel(20, 23), s.pixel(23, 20));
    }

    /// The table gives the code the transfer function gives, in every
    /// colour space, at the values where the code changes and between them.
    #[test]
    fn code_table_matches_the_transfer_function() {
        use crate::colour::Encoding;
        for encoding in [
            Encoding::Srgb,
            Encoding::Rec709,
            Encoding::Rec2020,
            Encoding::Rec2020Pq,
            Encoding::Rec2020Hlg,
        ] {
            let space = ColourSpace {
                encoding,
                graphics_white: 203.0,
            };
            let codes = Codes::new(space);
            let exact = |v: f32| (space.encode(v) * 255.0 + 0.5) as u8;
            let mut values = vec![
                -1.0,
                0.0,
                f32::MIN_POSITIVE,
                1.0,
                2.0,
                1.0e6,
                f32::INFINITY,
                f32::NAN,
            ];
            for r in codes.reach.iter().flatten().filter(|r| r.is_finite()) {
                let bits = r.to_bits();
                values.extend([bits.saturating_sub(1), bits, bits + 1].map(f32::from_bits));
            }
            values.extend((0..=200_000).map(|i| i as f32 / 100_000.0));
            values.extend((0..=10_000).map(|i| i as f32 / 100.0));
            for v in values {
                assert_eq!(codes.code(v), exact(v), "{encoding:?} at {v}");
            }
        }
    }

    /// The fast eight-bit conversion writes the bytes the general one does,
    /// and a kept buffer ends up the same as a new one.
    #[test]
    fn eight_bit_conversion_matches_and_reuses_its_buffer() {
        let space = ColourSpace::default();
        let mut first = Surface::new(40, 30);
        for (i, p) in first.px.iter_mut().enumerate() {
            if i % 40 < 25 && i / 40 < 20 {
                let a = (i % 7) as f32 / 6.0;
                *p = [
                    a * (i % 11) as f32 / 10.0,
                    a * (i % 5) as f32 / 4.0,
                    a * 0.5,
                    a,
                ];
            }
        }
        first.mark(Bounds {
            x0: 0,
            y0: 0,
            x1: 25,
            y1: 20,
        });
        let mut second = Surface::new(40, 30);
        second.px[40 * 25 + 30] = [0.2, 0.1, 0.05, 0.4];
        second.mark(Bounds {
            x0: 30,
            y0: 25,
            x1: 31,
            y1: 26,
        });

        let mut kept = Vec::new();
        first.to_rgba8_into(space, &mut kept, None);
        assert_eq!(kept, first.to_rgba(space, Depth::Eight));
        second.to_rgba8_into(space, &mut kept, first.dirty());
        assert_eq!(kept, second.to_rgba(space, Depth::Eight));

        // Clearing leaves nothing behind.
        first.clear();
        assert!(first.px.iter().all(|p| *p == [0.0; 4]) && first.dirty().is_none());
    }

    /// The shape-only shadow is the picture the pixel blur made, to within
    /// rounding.
    #[test]
    fn shadow_matches_blurring_the_tinted_shape() {
        let mut shape = Surface::new(64, 48);
        for y in 10..30 {
            for x in 20..44 {
                shape.px[y * 64 + x] = [0.3, 0.2, 0.1, if (x + y) % 3 == 0 { 0.5 } else { 1.0 }];
            }
        }
        shape.mark(Bounds {
            x0: 20,
            y0: 10,
            x1: 44,
            y1: 30,
        });
        let tint = [0.0, 0.0, 0.1, 0.6];

        let mut expected = Surface::new(64, 48);
        expected.draw_offset(&shape, 1.0, 3, -2, Some(tint));
        expected.gaussian_blur(2.5, 1.5);
        let mut shadow = Surface::new(64, 48);
        shadow.draw_shadow(&shape, (3, -2), tint, 2.5, 1.5);

        assert_eq!(shadow.dirty(), expected.dirty());
        for (a, b) in shadow.px.iter().zip(&expected.px) {
            for c in 0..4 {
                assert!((a[c] - b[c]).abs() < 1e-6, "{a:?} against {b:?}");
            }
        }
    }
}
