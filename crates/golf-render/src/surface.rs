//! A frame buffer in linear light with premultiplied alpha, and the
//! operations the renderer composites with.

use crate::par;
use tiny_skia::{FillRule, Mask, Path, Transform};

use crate::colour::ColourSpace;
use crate::image::Image;
use crate::project::Projection;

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
    /// True for a surface made from a video frame: there is a picture here
    /// under whatever is drawn.
    picture: bool,
}

/// A plane of coverage placed on a surface: the shape of a shadow or an
/// outline. `left` and `top` are where its first sample lands, which may be
/// off the surface.
struct Shape {
    alpha: Vec<f32>,
    width: usize,
    left: i64,
    top: i64,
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
            picture: false,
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
        self.rows(b, |_, row| row.fill([0.0; 4]));
    }

    /// Calls `each` with every row of a rectangle of the surface, and the
    /// row's number. Rows may be worked on at the same time.
    fn rows(&mut self, b: Bounds, each: impl Fn(usize, &mut [[f32; 4]]) + Sync) {
        let stride = self.width as usize;
        let (x0, x1, y0, y1) = (b.x0 as usize, b.x1 as usize, b.y0 as usize, b.y1 as usize);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        par::bands(
            &mut self.px[y0 * stride..y1 * stride],
            stride,
            x1 - x0,
            |first, band| {
                for (n, row) in band.chunks_exact_mut(stride).enumerate() {
                    each(y0 + first + n, &mut row[x0..x1]);
                }
            },
        );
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
        let w = (b.x1 - b.x0) as usize;
        if w == 0 || opacity <= 0.0 {
            return;
        }
        self.rows(b, |y, row| {
            let from = (y - b.y0 as usize) * w;
            for (d, s) in row.iter_mut().zip(&px[from..from + w]) {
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
        });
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
        let covered = Bounds {
            x0,
            y0,
            x1: x0 + mask_width,
            y1: y0 + mask_height,
        };
        let over = |d: &mut [f32; 4], colour: [f32; 4], c: u8| {
            let k = f32::from(c) / 255.0;
            let inv = 1.0 - colour[3] * k;
            for i in 0..4 {
                d[i] = colour[i] * k + d[i] * inv;
            }
        };
        match paint {
            Paint::Solid(colour) => self.rows(covered, |y, dst| {
                let from = (y - y0 as usize) * mask_width as usize;
                let line = &coverage[from..from + mask_width as usize];
                for (d, &c) in dst.iter_mut().zip(line) {
                    if c != 0 {
                        over(d, *colour, c);
                    }
                }
            }),
            // A shader is whatever its maker made it, and stays on this
            // thread.
            Paint::Shader(shader) => {
                for (row, line) in coverage.chunks_exact(mask_width as usize).enumerate() {
                    let start = ((y0 + row as u32) * self.width + x0) as usize;
                    let dst = &mut self.px[start..start + mask_width as usize];
                    for (column, (d, &c)) in dst.iter_mut().zip(line).enumerate() {
                        if c != 0 {
                            let at = (
                                (x0 as usize + column) as f32 + 0.5,
                                (y0 as usize + row) as f32 + 0.5,
                            );
                            over(d, shader(at.0, at.1), c);
                        }
                    }
                }
            }
        }
        self.mark(covered);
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
        let onto = Bounds {
            x0: x0 as u32,
            y0: y0 as u32,
            x1: x1 as u32,
            y1: y1 as u32,
        };
        self.rows(onto, |y, dst_row| {
            let s0 = ((y as i64 - dy) * w + (x0 - dx)) as usize;
            let src_row = &src.px[s0..s0 + dst_row.len()];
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
        });
        self.mark(onto);
    }

    /// Fills a path, anti-aliased by coverage.
    pub(crate) fn fill_path(
        &mut self,
        path: &Path,
        transform: Transform,
        paint: &Paint,
        rule: FillRule,
    ) {
        if matches!(paint, Paint::Solid(c) if c[3] <= 0.0) {
            return;
        }
        if let Some((b, mask)) = coverage(path, transform, rule, self.width, self.height) {
            self.blend_mask(b.x0, b.y0, b.x1 - b.x0, &mask, paint);
        }
    }

    /// A Gaussian blur with the given standard deviations, in pixels.
    pub(crate) fn gaussian_blur(&mut self, sigma_x: f32, sigma_y: f32) {
        let Some(b) = self.dirty else { return };
        let (bx, by) = (Blur::new(sigma_x), Blur::new(sigma_y));
        let (rx, ry) = (bx.reach(), by.reach());
        // The plane is the drawing with room around it for the blur to
        // spread into, whether or not that room is on the surface: what
        // spreads off one pass may spread back on the next.
        let (bw, bh) = ((b.x1 - b.x0) as usize, (b.y1 - b.y0) as usize);
        let (w, h) = (bw + 2 * rx, bh + 2 * ry);
        let stride = self.width as usize;
        let mut plane = vec![[0.0f32; 4]; w * h];
        for y in 0..bh {
            let from = (b.y0 as usize + y) * stride + b.x0 as usize;
            plane[(y + ry) * w + rx..][..bw].copy_from_slice(&self.px[from..from + bw]);
        }
        blur_plane(&mut plane, w, h, &bx, &by);

        let out = b.grown(rx as u32, ry as u32, self.width, self.height);
        let n = (out.x1 - out.x0) as usize;
        for y in out.y0..out.y1 {
            let from =
                (y as usize + ry - b.y0 as usize) * w + (out.x0 as usize + rx - b.x0 as usize);
            let to = y as usize * stride + out.x0 as usize;
            self.px[to..to + n].copy_from_slice(&plane[from..from + n]);
        }
        self.mark(out);
    }

    /// Puts this surface's shadow under what it holds: its shape, moved by
    /// whole pixels, blurred, in one premultiplied colour. A shadow has one
    /// colour, so only the shape is blurred, which is a quarter of the work
    /// of blurring pixels.
    pub(crate) fn shadow_under(
        &mut self,
        offset: (i64, i64),
        tint: [f32; 4],
        sigma_x: f32,
        sigma_y: f32,
    ) {
        if let Some(shape) = self.shadow_shape(offset, sigma_x, sigma_y) {
            self.tint_under(&shape, tint);
        }
    }

    /// Puts this surface's outline under what it holds: every point within
    /// `rx` (across) and `ry` (down) of its shape, in one premultiplied
    /// colour. The outline is as strong under a faint part of the shape as
    /// under a solid one: the shape's alpha says where its edge is, not how
    /// strong the outline is.
    pub(crate) fn outline_under(&mut self, rx: f32, ry: f32, tint: [f32; 4]) {
        if let Some(shape) = self.outline_shape(rx, ry) {
            self.tint_under(&shape, tint);
        }
    }

    /// The shadow of `src` alone, on this surface, which must be empty and
    /// the same size.
    #[cfg(test)]
    pub(crate) fn draw_shadow(
        &mut self,
        src: &Surface,
        offset: (i64, i64),
        tint: [f32; 4],
        sigma_x: f32,
        sigma_y: f32,
    ) {
        debug_assert!(self.dirty.is_none());
        if let Some(shape) = src.shadow_shape(offset, sigma_x, sigma_y) {
            self.tint_under(&shape, tint);
        }
    }

    /// The outline of `src` alone, on this surface, which must be empty and
    /// the same size.
    #[cfg(test)]
    pub(crate) fn draw_outline(&mut self, src: &Surface, rx: f32, ry: f32, tint: [f32; 4]) {
        debug_assert!(self.dirty.is_none());
        if let Some(shape) = src.outline_shape(rx, ry) {
            self.tint_under(&shape, tint);
        }
    }

    /// This surface's alpha, with `pad` samples of room on every side.
    fn alpha_plane(&self, b: Bounds, pad_x: usize, pad_y: usize) -> (Vec<f32>, usize, usize) {
        let (bw, bh) = ((b.x1 - b.x0) as usize, (b.y1 - b.y0) as usize);
        let (w, h) = (bw + 2 * pad_x, bh + 2 * pad_y);
        let stride = self.width as usize;
        let mut shape = vec![0.0f32; w * h];
        par::bands(
            &mut shape[pad_y * w..(pad_y + bh) * w],
            w,
            bw,
            |first, band| {
                for (n, row) in band.chunks_exact_mut(w).enumerate() {
                    let from = (b.y0 as usize + first + n) * stride + b.x0 as usize;
                    for (a, p) in row[pad_x..pad_x + bw].iter_mut().zip(&self.px[from..]) {
                        *a = p[3];
                    }
                }
            },
        );
        (shape, w, h)
    }

    /// The shape of this surface's shadow: its alpha, moved and blurred.
    fn shadow_shape(&self, (dx, dy): (i64, i64), sigma_x: f32, sigma_y: f32) -> Option<Shape> {
        let b = self.dirty?;
        let (bx, by) = (Blur::new(sigma_x), Blur::new(sigma_y));
        let (rx, ry) = (bx.reach(), by.reach());
        let (mut alpha, w, h) = self.alpha_plane(b, rx, ry);
        blur_plane(&mut alpha, w, h, &bx, &by);
        Some(Shape {
            alpha,
            width: w,
            left: i64::from(b.x0) + dx - rx as i64,
            top: i64::from(b.y0) + dy - ry as i64,
        })
    }

    /// The shape of this surface's outline: 1 wherever its alpha is within
    /// the given distance.
    fn outline_shape(&self, rx: f32, ry: f32) -> Option<Shape> {
        let b = self.dirty?;
        let (rx, ry) = (rx.max(0.0), ry.max(0.0));
        // The outline's soft edge runs a pixel past its width.
        let (pad_x, pad_y) = (rx.ceil() as usize + 1, ry.ceil() as usize + 1);
        let (alpha, w, h) = self.alpha_plane(b, pad_x, pad_y);
        Some(Shape {
            alpha: spread(&alpha, w, h, rx, ry),
            width: w,
            left: i64::from(b.x0) - pad_x as i64,
            top: i64::from(b.y0) - pad_y as i64,
        })
    }

    /// Paints a shape in one premultiplied colour under what this surface
    /// holds, as if the shape had been painted on an empty surface and this
    /// one composited over it.
    fn tint_under(&mut self, shape: &Shape, tint: [f32; 4]) {
        let (w, h) = (shape.width, shape.alpha.len() / shape.width.max(1));
        let (sw, sh) = (i64::from(self.width), i64::from(self.height));
        let (left, top) = (shape.left, shape.top);
        let (x0, x1) = (left.clamp(0, sw), (left + w as i64).clamp(0, sw));
        let (y0, y1) = (top.clamp(0, sh), (top + h as i64).clamp(0, sh));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let onto = Bounds {
            x0: x0 as u32,
            y0: y0 as u32,
            x1: x1 as u32,
            y1: y1 as u32,
        };
        self.rows(onto, |y, row| {
            let from = (y as i64 - top) as usize * w + (x0 - left) as usize;
            let alpha = &shape.alpha[from..from + row.len()];
            for (d, a) in row.iter_mut().zip(alpha) {
                let under = tint.map(|t| t * a);
                if d[3] == 0.0 {
                    *d = under;
                } else {
                    let inv = 1.0 - d[3];
                    for i in 0..4 {
                        d[i] += under[i] * inv;
                    }
                }
            }
        });
        self.mark(onto);
    }

    /// Draws a flat picture as it looks pinned to four points. This surface
    /// must be empty. `flat` holds the picture in its top-left `size`
    /// pixels, which need not be whole numbers; `to_flat` takes a point of
    /// this surface to the point of `flat` it shows, and `quad` is where
    /// the picture's corners land here.
    ///
    /// A sample is taken from `flat` by bilinear interpolation. A pixel
    /// that shows the picture at about its own size or larger is one
    /// sample, at its centre; one that shows it squeezed is the mean of up
    /// to four samples each way, spread evenly over the pixel, as many as
    /// there are flat pixels across it, to the nearest whole number. The picture's edge is a ramp one flat pixel
    /// wide, so a pinned edge is as smooth as a drawn one.
    pub(crate) fn draw_projected(
        &mut self,
        flat: &Surface,
        size: (f64, f64),
        to_flat: &Projection,
        quad: [(f64, f64); 4],
    ) {
        debug_assert!(self.dirty.is_none());
        let Some(source) = flat.dirty else { return };
        let ys = quad.iter().map(|p| p.1);
        let top = (ys.clone().fold(f64::INFINITY, f64::min) - 1.0).floor();
        let bottom = (ys.fold(f64::NEG_INFINITY, f64::max) + 1.0).ceil();
        let (y0, y1) = (top.max(0.0), bottom.min(f64::from(self.height)));
        if y1 <= y0 || y1.is_nan() || y0.is_nan() {
            return;
        }
        let stride = flat.width as usize;
        // A pixel of the flat picture, or nothing outside what was drawn.
        let tap = |x: i64, y: i64| -> [f32; 4] {
            let inside = x >= i64::from(source.x0)
                && x < i64::from(source.x1)
                && y >= i64::from(source.y0)
                && y < i64::from(source.y1);
            if inside {
                flat.px[y as usize * stride + x as usize]
            } else {
                [0.0; 4]
            }
        };
        let (w, h) = size;
        // One sample: the flat picture at a point, within its box.
        let sample = |u: f64, v: f64, share: f32, sum: &mut [f32; 4]| {
            let cover = (u + 0.5).clamp(0.0, 1.0)
                * (w - u + 0.5).clamp(0.0, 1.0)
                * (v + 0.5).clamp(0.0, 1.0)
                * (h - v + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                return;
            }
            let (fx, fy) = (u - 0.5, v - 0.5);
            let (ix, iy) = (fx.floor(), fy.floor());
            let (tx, ty) = ((fx - ix) as f32, (fy - iy) as f32);
            let (ix, iy) = (ix as i64, iy as i64);
            let taps = [
                (tap(ix, iy), (1.0 - tx) * (1.0 - ty)),
                (tap(ix + 1, iy), tx * (1.0 - ty)),
                (tap(ix, iy + 1), (1.0 - tx) * ty),
                (tap(ix + 1, iy + 1), tx * ty),
            ];
            for (pixel, weight) in taps {
                let weight = weight * cover as f32 * share;
                for c in 0..4 {
                    sum[c] += pixel[c] * weight;
                }
            }
        };
        let m = to_flat.rows();
        let mut marked: Option<Bounds> = None;
        for y in y0 as u32..y1 as u32 {
            // The pixels of this row that the four points can reach.
            let Some((left, right)) = span(&quad, f64::from(y) - 1.0, f64::from(y) + 2.0) else {
                continue;
            };
            let x0 = (left - 1.0).floor().max(0.0);
            let x1 = (right + 1.0).ceil().min(f64::from(self.width));
            if x1 <= x0 || x1.is_nan() || x0.is_nan() {
                continue;
            }
            let (x0, x1) = (x0 as u32, x1 as u32);
            let row = Bounds {
                x0,
                y0: y,
                x1,
                y1: y + 1,
            };
            marked = Some(marked.map_or(row, |b| b.union(row)));
            let yc = f64::from(y) + 0.5;
            for x in x0..x1 {
                let xc = f64::from(x) + 0.5;
                let depth = m[6] * xc + m[7] * yc + m[8];
                if depth <= 1e-9 {
                    continue;
                }
                let u = (m[0] * xc + m[1] * yc + m[2]) / depth;
                let v = (m[3] * xc + m[4] * yc + m[5]) / depth;
                // How many flat pixels one pixel here is, across and down.
                let length = |a: f64, b: f64| (a * a + b * b).sqrt() / depth;
                let across = length(m[0] - u * m[6], m[3] - v * m[6]);
                let down = length(m[1] - u * m[7], m[4] - v * m[7]);
                let count = |flat_pixels: f64| flat_pixels.round().clamp(1.0, 4.0) as u32;
                let (nx, ny) = (count(across), count(down));
                let mut sum = [0.0f32; 4];
                if nx == 1 && ny == 1 {
                    sample(u, v, 1.0, &mut sum);
                } else {
                    let share = 1.0 / (nx * ny) as f32;
                    for j in 0..ny {
                        for i in 0..nx {
                            let sx = f64::from(x) + (f64::from(i) + 0.5) / f64::from(nx);
                            let sy = f64::from(y) + (f64::from(j) + 0.5) / f64::from(ny);
                            if let Some((u, v)) = to_flat.map(sx, sy) {
                                sample(u, v, share, &mut sum);
                            }
                        }
                    }
                }
                self.px[y as usize * self.width as usize + x as usize] = sum;
            }
        }
        if let Some(b) = marked {
            self.mark(b);
        }
    }

    /// Whether this surface was made from a video frame.
    pub fn holds_picture(&self) -> bool {
        self.picture
    }

    /// Draws frosted glass on this surface, which must be empty and the same
    /// size: within the shape of `stencil`, the picture in `under` blurred,
    /// with the premultiplied colour `tint` over it.
    ///
    /// Beyond the edge of the frame the picture's edge repeats, so that the
    /// blur does not darken towards it. When `under` holds no picture there
    /// is nothing to blur, and the result is the tint alone.
    pub(crate) fn draw_backdrop(
        &mut self,
        under: &Surface,
        stencil: &Surface,
        sigma_x: f32,
        sigma_y: f32,
        tint: [f32; 4],
    ) {
        debug_assert_eq!((self.width, self.height), (stencil.width, stencil.height));
        debug_assert_eq!((self.width, self.height), (under.width, under.height));
        debug_assert!(self.dirty.is_none());
        let Some(b) = stencil.dirty else { return };
        let (bw, bh) = ((b.x1 - b.x0) as usize, (b.y1 - b.y0) as usize);
        let stride = self.width as usize;

        // The picture under the shape, with room around it for the blur.
        let (bx, by) = (Blur::new(sigma_x), Blur::new(sigma_y));
        let (rx, ry) = (bx.reach(), by.reach());
        let w = bw + 2 * rx;
        let mut plane = Vec::new();
        if under.picture {
            let h = bh + 2 * ry;
            plane.reserve_exact(w * h);
            let across = |x: usize| (b.x0 as usize + x).saturating_sub(rx).min(stride - 1);
            for y in 0..h {
                let from = (b.y0 as usize + y)
                    .saturating_sub(ry)
                    .min(self.height as usize - 1);
                let row = &under.px[from * stride..(from + 1) * stride];
                plane.extend((0..w).map(|x| row[across(x)]));
            }
            blur_plane(&mut plane, w, h, &bx, &by);
        }

        let clear = 1.0 - tint[3];
        for y in 0..bh {
            let at = (b.y0 as usize + y) * stride + b.x0 as usize;
            for x in 0..bw {
                let a = stencil.px[at + x][3];
                if a <= 0.0 {
                    continue;
                }
                let base = if plane.is_empty() {
                    [0.0; 4]
                } else {
                    plane[(y + ry) * w + x + rx]
                };
                self.px[at + x] = std::array::from_fn(|c| (base[c] * clear + tint[c]) * a);
            }
        }
        self.mark(b);
    }

    /// Composites `src` over this surface as [`Surface::draw`] does at full
    /// opacity, leaving `src` holding nothing worth keeping. Where this
    /// surface is still empty the two change places, which costs nothing.
    pub(crate) fn take(&mut self, src: &mut Surface) {
        debug_assert_eq!((self.width, self.height), (src.width, src.height));
        if self.dirty.is_none() && !self.picture && !src.picture {
            std::mem::swap(&mut self.px, &mut src.px);
            std::mem::swap(&mut self.dirty, &mut src.dirty);
        } else {
            self.draw(src, 1.0);
        }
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
        self.rows(b, |y, row| {
            let from = y * stride + b.x0 as usize;
            for (d, s) in row.iter_mut().zip(&src.px[from..]) {
                if s[3] > 0.0 {
                    *d = mode.composite(s.map(|v| v * opacity), *d);
                }
            }
        });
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
        let (x0, x1, y0, y1) = (b.x0 as usize, b.x1 as usize, b.y0 as usize, b.y1 as usize);
        let rows = &mut out[y0 * stride * sample..y1 * stride * sample];
        par::bands(rows, stride * sample, x1 - x0, |first, band| {
            let mut last = ([u32::MAX; 4], [0.0f32; 4]);
            for (n, bytes) in band.chunks_exact_mut(stride * sample).enumerate() {
                let y = y0 + first + n;
                let row = &self.px[y * stride + x0..y * stride + x1];
                for (x, p) in (x0..).zip(row) {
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
                        depth.put(bytes, x * 4 + c, *v);
                    }
                }
            }
        });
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
            let (x0, x1, y0, y1) = (b.x0 as usize, b.x1 as usize, b.y0 as usize, b.y1 as usize);
            let rows = &mut out[y0 * stride * 4..y1 * stride * 4];
            par::bands(rows, stride * 4, x1 - x0, |first, band| {
                let mut last = ([u32::MAX; 4], [0u8; 4]);
                for (n, bytes) in band.chunks_exact_mut(stride * 4).enumerate() {
                    let y = y0 + first + n;
                    let row = &self.px[y * stride + x0..y * stride + x1];
                    codes.encode_row(row, &mut bytes[x0 * 4..x1 * 4], &mut last);
                }
            });
        });
    }

    /// The pixels of a rectangle of the surface as [`Surface::to_rgba8_into`]
    /// writes them, row by row with nothing between the rows.
    pub(crate) fn rgba8_of(&self, space: ColourSpace, b: Bounds) -> Vec<u8> {
        let (stride, w) = (self.width as usize, (b.x1 - b.x0) as usize);
        let mut out = vec![0u8; w * (b.y1 - b.y0) as usize * 4];
        CODES.with_borrow_mut(|codes| {
            if codes.as_ref().is_none_or(|c| c.space != space) {
                *codes = Some(Codes::new(space));
            }
            let codes = codes.as_ref().expect("just made");
            let mut last = ([u32::MAX; 4], [0u8; 4]);
            for (y, bytes) in (b.y0 as usize..b.y1 as usize).zip(out.chunks_exact_mut(w * 4)) {
                let row = &self.px[y * stride + b.x0 as usize..y * stride + b.x1 as usize];
                codes.encode_row(row, bytes, &mut last);
            }
        });
        out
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
        let (x0, x1, y0, y1) = (b.x0 as usize, b.x1 as usize, b.y0 as usize, b.y1 as usize);
        let line = stride * 3 * depth.bytes();
        par::bands(
            &mut frame[y0 * line..y1 * line],
            line,
            x1 - x0,
            |first, band| {
                for (n, samples) in band.chunks_exact_mut(line).enumerate() {
                    let y = y0 + first + n;
                    for x in x0..x1 {
                        let p = self.px[y * stride + x];
                        if p[3] <= 0.0 {
                            continue;
                        }
                        let inv = 1.0 - p[3];
                        for (c, v) in p.iter().take(3).enumerate() {
                            let sample = x * 3 + c;
                            let under = table[depth.get(samples, sample)];
                            depth.put(samples, sample, space.encode(v + under * inv));
                        }
                    }
                }
            },
        );
    }

    /// An opaque surface holding a frame encoded for `space`, three samples
    /// per pixel: a backdrop to render onto, so that blend modes and the
    /// `backdrop` filter see the video. Nothing counts as drawn yet.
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
        let mut px = vec![[0.0f32; 4]; count];
        let stride = width as usize;
        par::bands(&mut px, stride, stride, |first, band| {
            for (i, p) in (first * stride..).zip(band) {
                let c = |n| table[depth.get(frame, i * 3 + n)];
                *p = [c(0), c(1), c(2), 1.0];
            }
        });
        Surface {
            width,
            height,
            px,
            dirty: None,
            picture: true,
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
        let (x0, x1, y0, y1) = (b.x0 as usize, b.x1 as usize, b.y0 as usize, b.y1 as usize);
        let line = stride * 3 * depth.bytes();
        par::bands(
            &mut frame[y0 * line..y1 * line],
            line,
            x1 - x0,
            |first, band| {
                for (n, samples) in band.chunks_exact_mut(line).enumerate() {
                    let y = y0 + first + n;
                    for x in x0..x1 {
                        let p = self.px[y * stride + x];
                        for (c, v) in p.iter().take(3).enumerate() {
                            depth.put(samples, x * 3 + c, space.encode(*v));
                        }
                    }
                }
            },
        );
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
    /// The code of each of `START` values spread evenly from 0 to 1: where
    /// to start looking in `reach`.
    start: Vec<u8>,
}

/// How many values `Codes::start` holds.
const START: usize = 4096;

impl Codes {
    fn new(space: ColourSpace) -> Codes {
        if space.is_hdr() {
            return Codes {
                space,
                reach: None,
                start: Vec::new(),
            };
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
        let start = (0..START)
            .map(|n| {
                let linear = n as f32 / (START - 1) as f32;
                reach.partition_point(|r| *r <= linear) as u8
            })
            .collect();
        Codes {
            space,
            reach: Some(reach),
            start,
        }
    }

    /// Writes a row of pixels as straight-alpha bytes, leaving the bytes of
    /// a transparent pixel as they are. `last` carries the last pixel
    /// converted from one row to the next: graphics are mostly runs of one
    /// colour, and a pixel the same as the last needs no conversion.
    fn encode_row(&self, row: &[[f32; 4]], bytes: &mut [u8], last: &mut ([u32; 4], [u8; 4])) {
        for (p, o) in row.iter().zip(bytes.chunks_exact_mut(4)) {
            let a = p[3].clamp(0.0, 1.0);
            if a <= 0.0 {
                continue;
            }
            let bits = p.map(f32::to_bits);
            if bits != last.0 {
                // Greys, black and white among them, are most of what a
                // shadow or the edge of white text holds: one channel then
                // answers for all three.
                let r = if p[0] == 0.0 {
                    self.code(0.0)
                } else {
                    self.code(p[0] / a)
                };
                let rgb = if bits[0] == bits[1] && bits[1] == bits[2] {
                    [r; 3]
                } else {
                    [r, self.code(p[1] / a), self.code(p[2] / a)]
                };
                *last = (bits, [rgb[0], rgb[1], rgb[2], (a * 255.0 + 0.5) as u8]);
            }
            o.copy_from_slice(&last.1);
        }
    }

    /// The eight-bit code of a linear value.
    #[inline]
    fn code(&self, linear: f32) -> u8 {
        // How many codes the value reaches. NaN reaches none, as the
        // function gives it zero.
        match &self.reach {
            Some(reach) => {
                // Start from the code of the value just below, then step to
                // the answer: a step or two but at the very dark end.
                let at = (linear * (START - 1) as f32) as usize;
                let mut code = usize::from(self.start[at.min(START - 1)]);
                while code > 0 && reach[code - 1] > linear {
                    code -= 1;
                }
                while code < 255 && reach[code] <= linear {
                    code += 1;
                }
                code as u8
            }
            None => (self.space.encode(linear) * 255.0 + 0.5) as u8,
        }
    }
}

/// How much of each pixel a filled path covers, on a surface of the given
/// size: the rectangle of pixels the path can touch, and a byte for each,
/// row by row. Nothing where the path is off the surface.
pub(crate) fn coverage(
    path: &Path,
    transform: Transform,
    rule: FillRule,
    width: u32,
    height: u32,
) -> Option<(Bounds, Vec<u8>)> {
    let bounds = path.bounds().transform(transform)?;
    let clamp = |v: f32, max: u32| v.clamp(0.0, max as f32) as u32;
    let x0 = clamp(bounds.left().floor() - 1.0, width);
    let y0 = clamp(bounds.top().floor() - 1.0, height);
    let x1 = clamp(bounds.right().ceil() + 1.0, width);
    let y1 = clamp(bounds.bottom().ceil() + 1.0, height);
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    let mut mask = Mask::new(x1 - x0, y1 - y0)?;
    let shifted = transform.post_translate(-(x0 as f32), -(y0 as f32));
    mask.fill_path(path, rule, true, shifted);
    Some((Bounds { x0, y0, x1, y1 }, mask.take()))
}

/// The weights of a blur along one axis and how many come before the
/// sample itself: see [`crate::blur_kernel`]. For a wide blur they are the
/// three boxes run one after another.
pub(crate) fn blur_kernel(sigma: f32) -> (Vec<f32>, usize) {
    let mut passes = blur_passes(sigma, usize::MAX).unwrap_or_default();
    passes.pop().unwrap_or((vec![1.0], 0))
}

/// A blur along one axis as passes of no more than `most` samples each,
/// run one after another: see [`crate::blur_passes`]. A wide blur is three
/// boxes, and as many of those as fit go into each pass.
pub(crate) fn blur_passes(sigma: f32, most: usize) -> Option<Vec<(Vec<f32>, usize)>> {
    let boxes = match Blur::new(sigma) {
        Blur::Exact(kernel) => {
            let before = kernel.len() / 2;
            return (kernel.len() <= most).then(|| vec![(kernel, before)]);
        }
        Blur::Boxes(boxes) => boxes,
    };
    let mut passes: Vec<(Vec<f32>, usize)> = Vec::new();
    for (before, after) in boxes {
        let width = before + after + 1;
        if width > most {
            return None;
        }
        match passes.last_mut() {
            Some((weights, reach_before)) if weights.len() + width - 1 <= most => {
                // Output x of a box sums inputs x - before to x + after.
                let k = 1.0 / width as f32;
                let mut next = vec![0.0f32; weights.len() + width - 1];
                for (i, w) in weights.iter().enumerate() {
                    for slot in &mut next[i..i + width] {
                        *slot += w * k;
                    }
                }
                *weights = next;
                *reach_before += before;
            }
            _ => passes.push((vec![1.0 / width as f32; width], before)),
        }
    }
    Some(passes)
}

/// The least and greatest x of a four-cornered shape between two heights,
/// if it reaches between them at all.
fn span(quad: &[(f64, f64); 4], top: f64, bottom: f64) -> Option<(f64, f64)> {
    let mut found: Option<(f64, f64)> = None;
    for i in 0..4 {
        let (a, b) = (quad[i], quad[(i + 1) % 4]);
        if a.1.max(b.1) < top || a.1.min(b.1) > bottom {
            continue;
        }
        // The part of this edge between the two heights.
        let at = |y: f64| {
            if a.1 == b.1 {
                a.0
            } else {
                a.0 + (b.0 - a.0) * (y.clamp(a.1.min(b.1), a.1.max(b.1)) - a.1) / (b.1 - a.1)
            }
        };
        let ends = if a.1 == b.1 {
            [a.0, b.0]
        } else {
            [at(top), at(bottom)]
        };
        for x in ends {
            found = Some(found.map_or((x, x), |(lo, hi)| (lo.min(x), hi.max(x))));
        }
    }
    found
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

/// Spreads a `w` by `h` plane of alpha by `rx` across and `ry` down: the
/// result is 1 wherever the shape is within that distance, falling to 0 over
/// the next pixel so that the edge is smooth.
///
/// It measures every sample's distance from the shape with a distance
/// transform (Felzenszwalb and Huttenlocher's): one pass along the rows and
/// one down the columns, whatever the distance spread. A sample the shape
/// covers in full is at no distance. One it covers in part, as along an
/// anti-aliased edge, stands for an edge that much short of the sample, so
/// spreading by nothing gives the shape back.
fn spread(src: &[f32], w: usize, h: usize, rx: f32, ry: f32) -> Vec<f32> {
    /// Further than any sample can be.
    const FAR: f32 = 1e20;
    let mut squared: Vec<f32> = src
        .iter()
        .map(|a| {
            if *a <= 0.0 {
                FAR
            } else {
                (1.0 - a.min(1.0)).powi(2)
            }
        })
        .collect();

    let n = w.max(h);
    let (mut line, mut out) = (vec![0.0f32; n], vec![0.0f32; n]);
    let (mut sites, mut bounds) = (vec![0usize; n], vec![0.0f32; n + 1]);
    for row in squared.chunks_exact_mut(w) {
        if row.iter().all(|d| *d >= FAR) {
            continue;
        }
        nearest(row, &mut out[..w], 1.0, &mut sites, &mut bounds);
        row.copy_from_slice(&out[..w]);
    }
    // Distances are counted in pixels across. When the outline is wider one
    // way than the other, a step down counts for more or less than one.
    let down = if ry > 0.0 { rx / ry } else { 1.0 };
    for x in 0..w {
        for y in 0..h {
            line[y] = squared[y * w + x];
        }
        if line[..h].iter().all(|d| *d >= FAR) {
            continue;
        }
        nearest(
            &line[..h],
            &mut out[..h],
            down * down,
            &mut sites,
            &mut bounds,
        );
        for y in 0..h {
            squared[y * w + x] = out[y];
        }
    }
    for d in &mut squared {
        *d = (rx + 1.0 - d.sqrt()).clamp(0.0, 1.0);
    }
    squared
}

/// One line of a squared distance transform: for each sample `p`, the least
/// of `step * (p - q)^2 + line[q]` over every sample `q`. Each `q` offers a
/// parabola, and the answer is the lowest of them at `p`; the parabolas that
/// are lowest somewhere are found in one pass and read off in another.
fn nearest(line: &[f32], out: &mut [f32], step: f32, sites: &mut [usize], bounds: &mut [f32]) {
    // Where the parabolas of `q` and `p` cross.
    let crossing = |q: usize, p: usize| {
        let (qf, pf) = (q as f32, p as f32);
        ((line[q] + step * qf * qf) - (line[p] + step * pf * pf)) / (2.0 * step * (qf - pf))
    };
    let mut k = 0;
    sites[0] = 0;
    bounds[0] = f32::NEG_INFINITY;
    bounds[1] = f32::INFINITY;
    for q in 1..line.len() {
        let mut at = crossing(q, sites[k]);
        while at <= bounds[k] {
            k -= 1;
            at = crossing(q, sites[k]);
        }
        k += 1;
        sites[k] = q;
        bounds[k] = at;
        bounds[k + 1] = f32::INFINITY;
    }
    k = 0;
    for (p, o) in out.iter_mut().enumerate() {
        while bounds[k + 1] < p as f32 {
            k += 1;
        }
        let q = sites[k];
        let gap = p as f32 - q as f32;
        *o = step * gap * gap + line[q];
    }
}

/// How one axis of a Gaussian blur is computed.
///
/// A narrow blur is a convolution with the Gaussian itself. A wide one is
/// three box blurs in a row, which is how SVG defines its Gaussian blur from
/// a standard deviation of 2 up: the result is within a few parts in a
/// hundred of the true curve, and a box blur costs the same at any width,
/// where the convolution costs more the wider it is.
enum Blur {
    Exact(Vec<f32>),
    /// Three boxes, each as the samples it takes before and after its own.
    Boxes([(usize, usize); 3]),
}

impl Blur {
    fn new(sigma: f32) -> Blur {
        if sigma < 2.0 {
            return Blur::Exact(kernel(sigma));
        }
        // The box width SVG gives for this standard deviation.
        let d = (sigma * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0 + 0.5).floor() as usize;
        if d % 2 == 1 {
            let r = (d - 1) / 2;
            Blur::Boxes([(r, r); 3])
        } else {
            // Two boxes of an even width, one leaning each way, then one a
            // sample wider: together they are centred.
            let half = d / 2;
            Blur::Boxes([(half, half - 1), (half - 1, half), (half, half)])
        }
    }

    /// Whether the blur leaves every sample as it is.
    fn is_nothing(&self) -> bool {
        matches!(self, Blur::Exact(kernel) if kernel.len() == 1)
    }

    /// How many samples to each side the blur spreads.
    fn reach(&self) -> usize {
        match self {
            Blur::Exact(kernel) => kernel.len() / 2,
            Blur::Boxes(boxes) => boxes.iter().map(|(before, after)| before.max(after)).sum(),
        }
    }
}

/// One box of a box blur where the box starts before the first sample:
/// the running total at its end, scaled.
#[inline]
fn box_from_start<T: Sample>(ends: &[T], out: &mut [T], k: f32) {
    for (o, end) in out.iter_mut().zip(ends) {
        *o = T::ZERO;
        o.add_scaled(*end, k);
    }
}

/// One box of a box blur: the running total at its end less the one just
/// before its start, scaled.
#[inline]
fn box_between<T: Sample>(ends: &[T], starts: &[T], out: &mut [T], k: f32) {
    for ((o, end), start) in out.iter_mut().zip(ends).zip(starts) {
        let mut sum = *end;
        sum.add_scaled(*start, -1.0);
        *o = T::ZERO;
        o.add_scaled(sum, k);
    }
}

/// A box blur of one row from its running totals, with `before` samples
/// before each sample and `after` after it in the box. The row is cut where
/// the box meets its ends, so that each stretch is one plain loop.
fn box_row<T: Sample>(totals: &[T], out: &mut [T], before: usize, after: usize, k: f32) {
    let w = totals.len();
    // From `lower` on, the box starts inside the row; from `upper` on, it
    // ends past the last sample, where the total is the row's.
    let lower = (before + 1).min(w);
    let upper = w.saturating_sub(after);
    let cuts = [0, lower.min(upper), lower.max(upper), w];
    let whole = [totals[w - 1]];
    for pair in cuts.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        if from == to {
            continue;
        }
        let out = &mut out[from..to];
        match (from >= lower, from >= upper) {
            (false, false) => box_from_start(&totals[from + after..to + after], out, k),
            (true, false) => box_between(
                &totals[from + after..to + after],
                &totals[from - before - 1..to - before - 1],
                out,
                k,
            ),
            (false, true) => {
                for o in out.iter_mut() {
                    box_from_start(&whole, std::slice::from_mut(o), k);
                }
            }
            (true, true) => {
                for (o, start) in out.iter_mut().zip(&totals[from - before - 1..]) {
                    box_between(
                        &whole,
                        std::slice::from_ref(start),
                        std::slice::from_mut(o),
                        k,
                    );
                }
            }
        }
    }
}

/// Blurs a `w` by `h` plane across and then down. Samples beyond its edges
/// count as nothing, so the caller leaves [`Blur::reach`] of room around
/// what it wants blurred.
fn blur_plane<T: Sample + Send + Sync>(
    plane: &mut Vec<T>,
    w: usize,
    h: usize,
    across: &Blur,
    down: &Blur,
) {
    if across.is_nothing() && down.is_nothing() {
        return;
    }
    let mut other = vec![T::ZERO; plane.len()];
    match across {
        Blur::Exact(_) if across.is_nothing() => {}
        Blur::Exact(kernel) => {
            par::bands(&mut other, w, w * kernel.len(), |first, band| {
                for (y, out) in (first..).zip(band.chunks_exact_mut(w)) {
                    convolve_row(&plane[y * w..(y + 1) * w], out, kernel);
                }
            });
            std::mem::swap(plane, &mut other);
        }
        Blur::Boxes(boxes) => {
            for &(before, after) in boxes {
                let k = 1.0 / (before + after + 1) as f32;
                par::bands2(plane, w, &mut other, w, w, |_, rows, outs| {
                    for (row, out) in rows.chunks_exact_mut(w).zip(outs.chunks_exact_mut(w)) {
                        // Turn the row into running totals; a box is then
                        // the difference of two of them.
                        for x in 1..w {
                            let previous = row[x - 1];
                            row[x].add_scaled(previous, 1.0);
                        }
                        box_row(row, out, before, after, k);
                    }
                });
                std::mem::swap(plane, &mut other);
            }
        }
    }
    match down {
        Blur::Exact(_) if down.is_nothing() => {}
        Blur::Exact(kernel) => {
            par::bands(&mut other, w, w * kernel.len(), |first, band| {
                for (y, out) in (first..).zip(band.chunks_exact_mut(w)) {
                    convolve_column(plane, w, h, y, out, kernel);
                }
            });
            std::mem::swap(plane, &mut other);
        }
        Blur::Boxes(boxes) => {
            for &(before, after) in boxes {
                let k = 1.0 / (before + after + 1) as f32;
                // Running totals down each column: a column is its own
                // sum, so the plane is cut upright.
                par::columns(plane, w, |rows| {
                    for y in 1..rows.len() {
                        let (above, below) = rows.split_at_mut(y);
                        for (s, p) in below[0].iter_mut().zip(above[y - 1].iter()) {
                            s.add_scaled(*p, 1.0);
                        }
                    }
                });
                par::bands(&mut other, w, w, |from, band| {
                    for (y, out) in (from..).zip(band.chunks_exact_mut(w)) {
                        let last = (y + after).min(h - 1) * w;
                        match y.checked_sub(before + 1).map(|f| f * w) {
                            Some(first) => box_between(
                                &plane[last..last + w],
                                &plane[first..first + w],
                                out,
                                k,
                            ),
                            None => box_from_start(&plane[last..last + w], out, k),
                        }
                    }
                });
                std::mem::swap(plane, &mut other);
            }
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

    /// A shadow put under a picture is the shadow alone with the picture
    /// drawn over it, sample for sample.
    #[test]
    fn a_shadow_put_under_matches_drawing_over_it() {
        let mut shape = Surface::new(64, 48);
        for y in 10..30 {
            for x in 20..44 {
                let a = [0.0, 0.5, 1.0][(x + y) % 3];
                shape.px[y * 64 + x] = [0.3 * a, 0.2 * a, 0.1 * a, a];
            }
        }
        shape.mark(Bounds {
            x0: 20,
            y0: 10,
            x1: 44,
            y1: 30,
        });
        let tint = [0.0, 0.0, 0.1, 0.6];
        for (offset, sigma) in [((3, -2), 2.5), ((0, 4), 0.0), ((-30, 40), 1.0)] {
            let mut expected = Surface::new(64, 48);
            expected.draw_shadow(&shape, offset, tint, sigma, sigma);
            expected.draw(&shape, 1.0);
            let mut under = shape.clone();
            under.shadow_under(offset, tint, sigma, sigma);
            assert_eq!(under.dirty(), expected.dirty());
            assert_eq!(under.px, expected.px);
        }
    }

    /// Taking a drawing is drawing it, whether or not the two can change
    /// places.
    #[test]
    fn taking_a_drawing_matches_drawing_it() {
        let mut drawing = Surface::new(8, 8);
        drawing.px[9] = [0.2, 0.1, 0.0, 0.5];
        drawing.mark(Bounds {
            x0: 1,
            y0: 1,
            x1: 2,
            y1: 2,
        });
        for start in [None, Some([0.0, 0.3, 0.0, 1.0])] {
            let mut expected = Surface::new(8, 8);
            let mut taker = Surface::new(8, 8);
            if let Some(colour) = start {
                expected.fill(colour);
                taker.fill(colour);
            }
            expected.draw(&drawing, 1.0);
            taker.take(&mut drawing.clone());
            assert_eq!(taker.dirty(), expected.dirty());
            assert_eq!(taker.px, expected.px);
        }
    }

    #[test]
    fn nearest_matches_the_plain_way() {
        let line: Vec<f32> = (0..41)
            .map(|i| match (i * 7919) % 11 {
                0 => 0.0,
                1 => 0.3,
                _ => 1e20,
            })
            .collect();
        for step in [1.0f32, 0.25, 4.0] {
            let mut out = vec![0.0; line.len()];
            let (mut sites, mut bounds) = (vec![0; line.len()], vec![0.0; line.len() + 1]);
            nearest(&line, &mut out, step, &mut sites, &mut bounds);
            for (p, got) in out.iter().enumerate() {
                let want = (0..line.len())
                    .map(|q| step * (p as f32 - q as f32).powi(2) + line[q])
                    .fold(f32::INFINITY, f32::min);
                assert!((got - want).abs() <= want * 1e-6, "step {step} at {p}");
            }
        }
    }

    #[test]
    fn an_outline_is_as_strong_under_a_faint_shape() {
        let mut faint = Surface::new(31, 31);
        for y in 10..20 {
            faint.blend_mask(10, y, 10, &[64; 10], &Paint::Solid([1.0; 4]));
        }
        let mut outline = Surface::new(31, 31);
        outline.draw_outline(&faint, 4.0, 4.0, [1.0; 4]);
        assert_eq!(outline.pixel(7, 15)[3], 1.0);
        assert_eq!(outline.pixel(15, 15)[3], 1.0);
        assert_eq!(outline.pixel(4, 15)[3], 0.0);
    }

    #[test]
    fn an_outline_is_a_disc_around_each_point() {
        let mut dot = Surface::new(31, 31);
        dot.blend_mask(15, 15, 1, &[255], &Paint::Solid([1.0; 4]));
        let mut outline = Surface::new(31, 31);
        outline.draw_outline(&dot, 4.0, 4.0, [0.0, 0.0, 0.5, 1.0]);
        let alpha = |x: u32, y: u32| outline.pixel(x, y)[3];
        // Full out to the width along the axes, nothing a pixel beyond it.
        assert_eq!(alpha(15, 15), 1.0);
        assert_eq!(alpha(19, 15), 1.0);
        assert_eq!(alpha(15, 11), 1.0);
        assert_eq!(alpha(20, 15), 0.0);
        assert_eq!(alpha(15, 21), 0.0);
        // A disc, not a square: the corner of the square is outside it.
        assert_eq!(alpha(19, 19), 0.0);
        assert!(alpha(18, 18) > 0.5);
        // The same in every direction.
        assert_eq!(alpha(17, 18), alpha(18, 17));
        assert_eq!(alpha(12, 13), alpha(18, 17));
        assert_eq!(outline.pixel(19, 15), [0.0, 0.0, 0.5, 1.0]);
        // A width of nothing is the shape itself.
        let mut same = Surface::new(31, 31);
        same.draw_outline(&dot, 0.0, 0.0, [1.0; 4]);
        assert_eq!(same.pixel(15, 15)[3], 1.0);
        assert_eq!(same.pixel(16, 15)[3], 0.0);
    }

    /// A blur in passes is the blur: the passes run one after another give
    /// the whole kernel, and none takes more samples than asked.
    #[test]
    fn a_blur_in_passes_is_the_blur() {
        for sigma in [0.0, 0.5, 1.9, 2.0, 6.0, 12.0, 12.5, 24.0, 30.0] {
            let (whole, whole_before) = blur_kernel(sigma);
            assert_eq!(
                blur_passes(sigma, usize::MAX).unwrap(),
                vec![(whole.clone(), whole_before)]
            );
            for most in [16, 32, 64] {
                let Some(passes) = blur_passes(sigma, most) else {
                    // Not even one box fits.
                    assert!(whole.len() > 3 * most - 2, "sigma {sigma} in {most}");
                    continue;
                };
                let (mut weights, mut before) = (vec![1.0f32], 0);
                for (pass, pass_before) in &passes {
                    assert!(pass.len() <= most, "sigma {sigma} in {most}");
                    let mut next = vec![0.0f32; weights.len() + pass.len() - 1];
                    for (i, w) in weights.iter().enumerate() {
                        for (slot, p) in next[i..].iter_mut().zip(pass) {
                            *slot += w * p;
                        }
                    }
                    weights = next;
                    before += pass_before;
                }
                assert_eq!(before, whole_before, "sigma {sigma} in {most}");
                assert_eq!(weights.len(), whole.len(), "sigma {sigma} in {most}");
                for (a, b) in weights.iter().zip(&whole) {
                    assert!((a - b).abs() < 1e-5, "sigma {sigma} in {most}");
                }
            }
        }
        // The cap at 3840x2160 is a standard deviation of 12 pixels: more
        // than 64 samples at once, and two passes of no more.
        assert!(blur_kernel(12.0).0.len() > 64);
        assert_eq!(blur_passes(12.0, 64).unwrap().len(), 2);
    }

    /// A frame taken in, drawn on, blurred and written back is the same
    /// whether or not its rows are shared between threads.
    #[test]
    fn threads_do_not_change_a_frame() {
        let (w, h) = (640u32, 360u32);
        let video: Vec<u8> = (0..w * h * 3).map(|i| (i * 7 % 251) as u8).collect();
        let space = ColourSpace::SRGB;
        let work = || {
            let mut frame = Surface::from_rgb(w, h, &video, space, Depth::Eight);
            let mut drawn = Surface::new(w, h);
            let coverage: Vec<u8> = (0..300 * 200).map(|i| (i * 13 % 256) as u8).collect();
            drawn.blend_mask(
                100,
                80,
                300,
                &coverage,
                &Paint::Solid([0.5, 0.25, 0.1, 0.8]),
            );
            drawn.shadow_under((9, 7), [0.0, 0.0, 0.0, 0.7], 6.0, 2.5);
            drawn.gaussian_blur(1.5, 4.0);
            drawn.outline_under(2.0, 2.0, [0.2, 0.0, 0.0, 1.0]);
            frame.blend(&drawn, 0.9, BlendMode::Screen);
            frame.draw_offset(&drawn, 0.5, -40, 30, Some([0.1, 0.2, 0.3, 0.6]));
            let mut written = video.clone();
            frame.write_rgb(&mut written, space, Depth::Eight);
            let mut over = video.clone();
            drawn.composite_over_rgb(&mut over, space, Depth::Eight);
            let mut eight = Vec::new();
            drawn.to_rgba8_into(space, &mut eight, None);
            drawn.clear();
            (written, over, eight, drawn.px, frame.px)
        };
        let alone = par::on_one_thread(work);
        let shared = work();
        assert!(alone == shared);
    }
}
