//! A frame buffer in linear light with premultiplied alpha, and the
//! operations the renderer composites with.

use std::sync::OnceLock;

use tiny_skia::{FillRule, Mask, Path, Transform};

/// A rectangle of pixels, half-open: `x0..x1` by `y0..y1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Bounds {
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

/// The sRGB transfer function, decoding: an encoded value in 0..=1 to linear.
pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// The sRGB transfer function, encoding: linear in 0..=1 to an encoded value.
pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn decode_table() -> &'static [f32; 256] {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| std::array::from_fn(|i| srgb_to_linear(i as f32 / 255.0)))
}

fn encode8(v: f32) -> u8 {
    (linear_to_srgb(v.clamp(0.0, 1.0)) * 255.0 + 0.5) as u8
}

/// Converts a straight-alpha sRGB colour to premultiplied linear.
pub fn premultiplied_linear(r: u8, g: u8, b: u8, a: u8) -> [f32; 4] {
    let t = decode_table();
    let a = f32::from(a) / 255.0;
    [
        t[usize::from(r)] * a,
        t[usize::from(g)] * a,
        t[usize::from(b)] * a,
        a,
    ]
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
        colour: [f32; 4],
    ) {
        if mask_width == 0 || coverage.is_empty() {
            return;
        }
        let mask_height = coverage.len() as u32 / mask_width;
        for (row, line) in coverage.chunks_exact(mask_width as usize).enumerate() {
            let start = ((y0 + row as u32) * self.width + x0) as usize;
            let dst = &mut self.px[start..start + mask_width as usize];
            for (d, &c) in dst.iter_mut().zip(line) {
                if c == 0 {
                    continue;
                }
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

    /// Fills a path with a solid colour, anti-aliased by coverage.
    pub(crate) fn fill_path(
        &mut self,
        path: &Path,
        transform: Transform,
        colour: [f32; 4],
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
        if x0 >= x1 || y0 >= y1 || colour[3] <= 0.0 {
            return;
        }
        let Some(mut mask) = Mask::new(x1 - x0, y1 - y0) else {
            return;
        };
        let shifted = transform.post_translate(-(x0 as f32), -(y0 as f32));
        mask.fill_path(path, rule, true, shifted);
        self.blend_mask(x0, y0, x1 - x0, mask.data(), colour);
    }

    /// A Gaussian blur with the given standard deviations, in pixels.
    pub(crate) fn gaussian_blur(&mut self, sigma_x: f32, sigma_y: f32) {
        let Some(b) = self.dirty else { return };
        let kernel = |sigma: f32| -> Vec<f32> {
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
        };
        let (kx, ky) = (kernel(sigma_x), kernel(sigma_y));
        let (rx, ry) = ((kx.len() / 2) as u32, (ky.len() / 2) as u32);
        let out = Bounds {
            x0: b.x0.saturating_sub(rx),
            y0: b.y0.saturating_sub(ry),
            x1: (b.x1 + rx).min(self.width),
            y1: (b.y1 + ry).min(self.height),
        };
        let (w, h) = ((out.x1 - out.x0) as usize, (out.y1 - out.y0) as usize);
        let stride = self.width as usize;
        let at = |x: usize, y: usize| (out.y0 as usize + y) * stride + out.x0 as usize + x;

        // Horizontal pass into a scratch buffer, then vertical pass back.
        let mut tmp = vec![[0.0f32; 4]; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0.0f32; 4];
                for (i, k) in kx.iter().enumerate() {
                    let sx = x as i64 + i as i64 - i64::from(rx);
                    if sx < 0 || sx >= w as i64 {
                        continue;
                    }
                    let p = self.px[at(sx as usize, y)];
                    for c in 0..4 {
                        acc[c] += p[c] * k;
                    }
                }
                tmp[y * w + x] = acc;
            }
        }
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0.0f32; 4];
                for (i, k) in ky.iter().enumerate() {
                    let sy = y as i64 + i as i64 - i64::from(ry);
                    if sy < 0 || sy >= h as i64 {
                        continue;
                    }
                    let p = tmp[sy as usize * w + x];
                    for c in 0..4 {
                        acc[c] += p[c] * k;
                    }
                }
                self.px[at(x, y)] = acc;
            }
        }
        self.mark(out);
    }

    /// The image as 8-bit sRGB with straight (not premultiplied) alpha, four
    /// bytes per pixel: what a PNG holds.
    pub fn to_rgba8(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.px.len() * 4];
        for (p, o) in self.px.iter().zip(out.chunks_exact_mut(4)) {
            let a = p[3].clamp(0.0, 1.0);
            if a > 0.0 {
                o[0] = encode8(p[0] / a);
                o[1] = encode8(p[1] / a);
                o[2] = encode8(p[2] / a);
                o[3] = (a * 255.0 + 0.5) as u8;
            }
        }
        out
    }

    /// Composites the surface over an opaque 8-bit sRGB frame, three bytes
    /// per pixel, in linear light. The frame must be the surface's size.
    pub fn composite_over_rgb8(&self, frame: &mut [u8]) {
        assert_eq!(frame.len(), self.px.len() * 3, "frame size mismatch");
        let Some(b) = self.dirty else { return };
        let table = decode_table();
        let stride = self.width as usize;
        for y in b.y0 as usize..b.y1 as usize {
            for x in b.x0 as usize..b.x1 as usize {
                let p = self.px[y * stride + x];
                if p[3] <= 0.0 {
                    continue;
                }
                let o = &mut frame[(y * stride + x) * 3..][..3];
                let inv = 1.0 - p[3];
                for c in 0..3 {
                    o[c] = encode8(p[c] + table[usize::from(o[c])] * inv);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_functions_round_trip() {
        for i in 0..=255u8 {
            let linear = srgb_to_linear(f32::from(i) / 255.0);
            assert_eq!(encode8(linear), i);
        }
        assert!((srgb_to_linear(0.5) - 0.214).abs() < 0.001);
    }

    #[test]
    fn blending_happens_in_linear_light() {
        // Half-covering black with white gives linear 0.5, which encodes to
        // 188 in sRGB; blending the encoded values would give 128.
        let mut s = Surface::new(1, 1);
        s.blend_mask(0, 0, 1, &[255], premultiplied_linear(0, 0, 0, 255));
        s.blend_mask(0, 0, 1, &[128], premultiplied_linear(255, 255, 255, 255));
        let rgba = s.to_rgba8();
        assert_eq!(rgba[3], 255);
        assert!((i32::from(rgba[0]) - 188).abs() <= 1, "{}", rgba[0]);
    }

    #[test]
    fn compositing_over_video_keeps_untouched_pixels() {
        let mut s = Surface::new(2, 1);
        s.blend_mask(0, 0, 1, &[255], premultiplied_linear(255, 0, 0, 255));
        let mut frame = [10, 20, 30, 40, 50, 60];
        s.composite_over_rgb8(&mut frame);
        assert_eq!(frame, [255, 0, 0, 40, 50, 60]);
    }

    #[test]
    fn blur_preserves_total_light_and_spreads_it() {
        let mut s = Surface::new(41, 41);
        s.blend_mask(20, 20, 1, &[255], [1.0, 1.0, 1.0, 1.0]);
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
}
