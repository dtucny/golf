//! Raster images: decoding PNG and JPEG, and the mip chain they are
//! sampled from.

use crate::colour::ColourSpace;

/// One size of an image, as premultiplied linear light.
pub(crate) struct Level {
    width: usize,
    height: usize,
    /// Image pixels across one pixel of this level.
    step: f32,
    px: Vec<[f32; 4]>,
}

impl Level {
    fn texel(&self, x: i64, y: i64) -> [f32; 4] {
        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            [0.0; 4]
        } else {
            self.px[y as usize * self.width + x as usize]
        }
    }

    /// The colour at a point given in pixels of the full-size image,
    /// bilinearly interpolated. Outside the image is transparent, which
    /// softens the edge by coverage.
    pub(crate) fn sample(&self, x: f32, y: f32) -> [f32; 4] {
        let (u, v) = (x / self.step - 0.5, y / self.step - 0.5);
        let (x0, y0) = (u.floor(), v.floor());
        let (fx, fy) = (u - x0, v - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let (a, b) = (self.texel(x0, y0), self.texel(x0 + 1, y0));
        let (c, d) = (self.texel(x0, y0 + 1), self.texel(x0 + 1, y0 + 1));
        [0, 1, 2, 3].map(|i| {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            top + (bottom - top) * fy
        })
    }

    /// The next level: half the size, each pixel the mean of up to four.
    fn halved(&self) -> Level {
        let (width, height) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let mut px = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let (x1, y1) = (
                    (x * 2 + 1).min(self.width - 1),
                    (y * 2 + 1).min(self.height - 1),
                );
                let at = |x: usize, y: usize| self.px[y * self.width + x];
                let (a, b, c, d) = (at(x * 2, y * 2), at(x1, y * 2), at(x * 2, y1), at(x1, y1));
                px.push([0, 1, 2, 3].map(|i| (a[i] + b[i] + c[i] + d[i]) / 4.0));
            }
        }
        Level {
            width,
            height,
            step: self.step * self.width as f32 / width as f32,
            px,
        }
    }
}

/// A decoded image.
pub struct Image {
    levels: Vec<Level>,
}

impl Image {
    /// Decodes a PNG or JPEG file. Its samples are taken as sRGB and
    /// converted to `space` as the document's own colours are.
    pub fn decode(bytes: &[u8], space: ColourSpace) -> Result<Image, String> {
        let (width, height, rgba) = match bytes {
            [0x89, b'P', b'N', b'G', ..] => decode_png(bytes)?,
            [0xFF, 0xD8, ..] => decode_jpeg(bytes)?,
            _ => return Err("not a PNG or JPEG image".into()),
        };
        if width == 0 || height == 0 {
            return Err("the image is empty".into());
        }
        let px = rgba
            .chunks_exact(4)
            .map(|p| space.graphics8([p[0], p[1], p[2], p[3]]))
            .collect();
        Ok(Image::from_linear(width, height, px))
    }

    /// An image from premultiplied linear pixels.
    pub(crate) fn from_linear(width: usize, height: usize, px: Vec<[f32; 4]>) -> Image {
        debug_assert_eq!(px.len(), width * height);
        let mut levels = vec![Level {
            width,
            height,
            step: 1.0,
            px,
        }];
        while let Some(last) = levels.last().filter(|l| l.width > 1 || l.height > 1) {
            let next = last.halved();
            levels.push(next);
        }
        Image { levels }
    }

    pub fn width(&self) -> usize {
        self.levels[0].width
    }

    pub fn height(&self) -> usize {
        self.levels[0].height
    }

    /// The level to sample when the image is drawn at `scale` output pixels
    /// per image pixel: the smallest that is still at least output size.
    pub(crate) fn level_for(&self, scale: f32) -> &Level {
        let index = if scale > 0.0 && scale < 1.0 {
            (1.0 / scale).log2().floor() as usize
        } else {
            0
        };
        &self.levels[index.min(self.levels.len() - 1)]
    }
}

/// Decodes to 8-bit straight RGBA.
fn decode_png(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let size = reader
        .output_buffer_size()
        .ok_or("the image is too large")?;
    let mut data = vec![0u8; size];
    let info = reader.next_frame(&mut data).map_err(|e| e.to_string())?;
    data.truncate(info.buffer_size());
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => data,
        png::ColorType::Rgb => data
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::GrayscaleAlpha => data
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Indexed => return Err("unexpected palette output".into()),
    };
    Ok((info.width as usize, info.height as usize, rgba))
}

/// Decodes to 8-bit RGBA, opaque.
fn decode_jpeg(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    use zune_jpeg::zune_core::{colorspace::ColorSpace, options::DecoderOptions};
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(bytes, options);
    let rgb = decoder.decode().map_err(|e| e.to_string())?;
    let (width, height) = decoder.dimensions().ok_or("the image has no dimensions")?;
    let rgba = rgb
        .chunks_exact(3)
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    Ok((width, height, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mip_levels_halve_down_to_one_pixel() {
        let image = Image::from_linear(5, 3, vec![[1.0; 4]; 15]);
        let sizes: Vec<_> = image.levels.iter().map(|l| (l.width, l.height)).collect();
        assert_eq!(sizes, [(5, 3), (3, 2), (2, 1), (1, 1)]);
        assert_eq!(image.level_for(1.0).width, 5);
        assert_eq!(image.level_for(3.0).width, 5);
        assert_eq!(image.level_for(0.4).width, 3);
        assert_eq!(image.level_for(0.001).width, 1);
    }

    #[test]
    fn sampling_interpolates_and_fades_at_the_edge() {
        let px = vec![[0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0, 1.0]];
        let image = Image::from_linear(2, 1, px);
        let level = image.level_for(1.0);
        assert_eq!(level.sample(0.5, 0.5), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(level.sample(1.0, 0.5), [0.5, 0.5, 0.5, 1.0]);
        // Half a pixel outside the edge is half covered.
        assert_eq!(level.sample(2.0, 0.5)[3], 0.5);
        assert_eq!(level.sample(5.0, 0.5)[3], 0.0);
    }

    #[test]
    fn rejects_what_it_cannot_decode() {
        assert!(Image::decode(b"GIF89a", ColourSpace::SRGB).is_err());
        assert!(Image::decode(b"\x89PNG\r\n\x1a\nnope", ColourSpace::SRGB).is_err());
    }
}
