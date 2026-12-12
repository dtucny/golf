//! The overlay's pixels in the form mpv takes them.

/// One frame as mpv's `bgra`: blue, green, red, alpha, with the colours
/// already multiplied by the alpha.
#[derive(Default)]
pub struct Frame {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    empty: bool,
}

impl Frame {
    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        self.pixels.clear();
        self.pixels.resize(width as usize * height as usize * 4, 0);
        self.empty = true;
    }

    /// Whether the last frame taken had nothing in it.
    pub fn is_empty(&self) -> bool {
        self.empty
    }

    /// Where the pixels are, for mpv to copy from.
    pub fn address(&self) -> usize {
        self.pixels.as_ptr() as usize
    }

    /// Converts the part of a frame inside `[x0, y0, x1, y1]` from
    /// straight-alpha RGBA. Pixels outside it are left as they were: only
    /// that rectangle is handed to mpv.
    pub fn take(&mut self, rgba: &[u8], [x0, y0, x1, y1]: [u32; 4]) {
        let (x1, y1) = (x1.min(self.width), y1.min(self.height));
        self.empty = x0 >= x1 || y0 >= y1 || rgba.len() != self.pixels.len();
        if self.empty {
            return;
        }
        let stride = self.width as usize * 4;
        for y in y0 as usize..y1 as usize {
            let row = y * stride + x0 as usize * 4..y * stride + x1 as usize * 4;
            let from = rgba[row.clone()].chunks_exact(4);
            let to = self.pixels[row].chunks_exact_mut(4);
            for (to, from) in to.zip(from) {
                let alpha = from[3] as u32;
                let scaled = |c: u8| ((c as u32 * alpha + 127) / 255) as u8;
                to.copy_from_slice(&[scaled(from[2]), scaled(from[1]), scaled(from[0]), from[3]]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Frame;

    #[test]
    fn converts_only_the_rectangle() {
        let mut frame = Frame::default();
        frame.resize(2, 1);
        // Half-transparent red, then opaque blue.
        frame.take(&[255, 0, 0, 128, 0, 0, 255, 255], [1, 0, 2, 1]);
        assert!(!frame.is_empty());
        assert_eq!(frame.pixels, [0, 0, 0, 0, 255, 0, 0, 255]);
        frame.take(&[255, 0, 0, 128, 0, 0, 255, 255], [0, 0, 2, 1]);
        assert_eq!(frame.pixels, [0, 0, 128, 128, 255, 0, 0, 255]);
    }

    #[test]
    fn an_empty_rectangle_is_an_empty_frame() {
        let mut frame = Frame::default();
        frame.resize(2, 1);
        frame.take(&[0; 8], [0, 0, 0, 0]);
        assert!(frame.is_empty());
    }
}
