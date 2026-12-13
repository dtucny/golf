//! Fonts and text layout: decoding font files, ordering mixed-direction
//! text by the Unicode Bidirectional Algorithm (UAX #9), shaping with
//! rustybuzz, breaking lines by UAX #14, and turning glyphs into outlines.

use rustybuzz::ttf_parser::{GlyphId, OutlineBuilder};
use tiny_skia::{Path, PathBuilder};
use unicode_bidi::{BidiInfo, Direction, Level};
use unicode_linebreak::{linebreaks, BreakOpportunity};

/// A font, held as an OpenType (sfnt) file in memory.
pub struct Font {
    data: Vec<u8>,
}

impl Font {
    /// Reads an OpenType, WOFF2 or WOFF file.
    pub fn load(bytes: &[u8]) -> Result<Font, String> {
        let data = match bytes.get(..4) {
            Some(b"wOF2") => wuff::decompress_woff2(bytes).map_err(|e| format!("{e:?}"))?,
            Some(b"wOFF") => return Err("WOFF 1 is not supported; use WOFF2 or OpenType".into()),
            _ => bytes.to_vec(),
        };
        let font = Font { data };
        font.face()?;
        Ok(font)
    }

    fn face(&self) -> Result<rustybuzz::Face<'_>, String> {
        rustybuzz::Face::from_slice(&self.data, 0).ok_or_else(|| "not a usable font".to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    Right,
}

/// How to set a block of text. Lengths are in canvas units.
pub struct TextBlock<'a> {
    pub text: &'a str,
    pub size: f32,
    /// The box width: lines wrap to it, or shrink to it with `shrink`.
    pub width: Option<f32>,
    pub align: Align,
    /// `fit="shrink"`: keep the text on one line and scale it down, never
    /// up, until it fits `width`.
    pub shrink: bool,
}

struct Line {
    /// Glyph id with its pen position in font units.
    glyphs: Vec<(GlyphId, i32, i32)>,
    advance: i32,
}

/// The paragraph direction of a block of text: that of its first strongly
/// directional character, left to right when it has none.
fn base_level(text: &str) -> Level {
    match unicode_bidi::get_base_direction(text) {
        Direction::Rtl => Level::rtl(),
        _ => Level::ltr(),
    }
}

/// Shapes one line. Its runs of each direction are shaped separately and
/// laid out in visual order, left to right.
fn shape(face: &rustybuzz::Face, text: &str, base: Level) -> Line {
    let mut line = Line {
        glyphs: Vec::new(),
        advance: 0,
    };
    let bidi = BidiInfo::new(text, Some(base));
    for paragraph in &bidi.paragraphs {
        let (levels, runs) = bidi.visual_runs(paragraph, paragraph.range.clone());
        for run in runs {
            let mut buffer = rustybuzz::UnicodeBuffer::new();
            buffer.push_str(&text[run.clone()]);
            buffer.set_direction(if levels[run.start].is_rtl() {
                rustybuzz::Direction::RightToLeft
            } else {
                rustybuzz::Direction::LeftToRight
            });
            buffer.guess_segment_properties();
            // A right-to-left run comes back in visual order already.
            let shaped = rustybuzz::shape(face, &[], buffer);
            for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
                line.glyphs.push((
                    GlyphId(info.glyph_id as u16),
                    line.advance + pos.x_offset,
                    pos.y_offset,
                ));
                line.advance += pos.x_advance;
            }
        }
    }
    line
}

/// Breaks text into lines no wider than `max` font units, at the
/// opportunities UAX #14 allows. A single word wider than `max` overflows.
fn wrap(face: &rustybuzz::Face, text: &str, max: Option<f32>) -> Vec<Line> {
    let base = base_level(text);
    let shape = |text: &str| shape(face, text, base);
    let mut lines = Vec::new();
    let mut start = 0;
    // The furthest allowed break that still fits on the current line.
    let mut fits: Option<usize> = None;
    for (index, opportunity) in linebreaks(text) {
        let candidate = shape(text[start..index].trim_end());
        let too_wide = max.is_some_and(|max| candidate.advance as f32 > max);
        if too_wide {
            if let Some(end) = fits.take() {
                lines.push(shape(text[start..end].trim_end()));
                start = end;
            }
        }
        if opportunity == BreakOpportunity::Mandatory {
            lines.push(shape(text[start..index].trim_end()));
            start = index;
            fits = None;
        } else {
            fits = Some(index);
        }
    }
    if start < text.len() {
        lines.push(shape(text[start..].trim_end()));
    }
    lines
}

struct Outline {
    builder: PathBuilder,
    scale: f32,
    x: f32,
    y: f32,
}

impl Outline {
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.scale, self.y - y * self.scale)
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.builder.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.builder.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (x1, y1) = self.point(x1, y1);
        let (x, y) = self.point(x, y);
        self.builder.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (x1, y1) = self.point(x1, y1);
        let (x2, y2) = self.point(x2, y2);
        let (x, y) = self.point(x, y);
        self.builder.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.builder.close();
    }
}

/// The rectangle one line of text occupies, in canvas units relative to the
/// text's origin. Across, it is the line's advance; down, it is the font's
/// ascent and descent with half the font's line gap above and below, so that
/// the rectangles of two lines meet exactly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineBox {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// Text as laid out: its glyph outlines and the rectangle of each line.
pub struct Layout {
    /// `None` when the text draws nothing, such as an empty string.
    pub path: Option<Path>,
    pub lines: Vec<LineBox>,
}

/// Lays text out and returns its glyph outlines as one path, in canvas units
/// relative to the text's origin: the baseline of the first line, at the
/// left, centre or right of each line according to `align`.
///
/// Returns `None` when the text draws nothing, such as an empty string.
#[cfg(test)]
fn outline(font: &Font, block: &TextBlock) -> Result<Option<Path>, String> {
    Ok(layout(font, block)?.path)
}

/// Lays text out: its outlines, as [`outline`] gives them, and its lines.
pub fn layout(font: &Font, block: &TextBlock) -> Result<Layout, String> {
    let face = font.face()?;
    let upem = face.units_per_em() as f32;
    let mut scale = block.size / upem;
    let wrap_width = match (block.width, block.shrink) {
        (Some(width), false) => Some(width / scale),
        _ => None,
    };
    let lines = wrap(&face, block.text, wrap_width);
    if block.shrink {
        if let Some(width) = block.width {
            let widest = lines.iter().map(|l| l.advance).max().unwrap_or(0) as f32 * scale;
            if widest > width {
                scale *= width / widest;
            }
        }
    }
    let line_height = f32::from(face.ascender() - face.descender() + face.line_gap()) * scale;
    let above = (f32::from(face.ascender()) + f32::from(face.line_gap()) / 2.0) * scale;
    let mut boxes = Vec::with_capacity(lines.len());

    let mut out = Outline {
        builder: PathBuilder::new(),
        scale,
        x: 0.0,
        y: 0.0,
    };
    for (index, line) in lines.iter().enumerate() {
        let width = line.advance as f32 * scale;
        let left = match block.align {
            Align::Left => 0.0,
            Align::Centre => -width / 2.0,
            Align::Right => -width,
        };
        let baseline = index as f32 * line_height;
        boxes.push(LineBox {
            left,
            top: baseline - above,
            right: left + width,
            bottom: baseline - above + line_height,
        });
        for &(glyph, x, y) in &line.glyphs {
            out.x = left + x as f32 * scale;
            out.y = index as f32 * line_height - y as f32 * scale;
            face.outline_glyph(glyph, &mut out);
        }
    }
    Ok(Layout {
        path: out.builder.finish(),
        lines: boxes,
    })
}

/// The plate behind text, as one path: a rectangle for each of `lines`
/// grown by the padding (`pad_x` across, `pad_y` down), with corners of
/// `radius`, which is held to half the shorter side. Rectangles that touch
/// or overlap are filled as one shape.
pub fn plate(lines: &[LineBox], pad_x: f32, pad_y: f32, radius: f32) -> Option<Path> {
    // How far a curve's control point sits from its end for a quarter circle.
    const ARC: f32 = 0.552_284_8;
    let mut builder = PathBuilder::new();
    for line in lines {
        let (l, t) = (line.left - pad_x, line.top - pad_y);
        let (r, b) = (line.right + pad_x, line.bottom + pad_y);
        if r <= l || b <= t {
            continue;
        }
        let radius = radius.clamp(0.0, (r - l).min(b - t) / 2.0);
        if radius <= 0.0 {
            builder.move_to(l, t);
            builder.line_to(r, t);
            builder.line_to(r, b);
            builder.line_to(l, b);
            builder.close();
            continue;
        }
        let c = radius * (1.0 - ARC);
        builder.move_to(l + radius, t);
        builder.line_to(r - radius, t);
        builder.cubic_to(r - c, t, r, t + c, r, t + radius);
        builder.line_to(r, b - radius);
        builder.cubic_to(r, b - c, r - c, b, r - radius, b);
        builder.line_to(l + radius, b);
        builder.cubic_to(l + c, b, l, b - c, l, b - radius);
        builder.line_to(l, t + radius);
        builder.cubic_to(l, t + c, l + c, t, l + radius, t);
        builder.close();
    }
    builder.finish()
}

/// The one rectangle that holds every line: the plate for a whole block.
pub fn block_box(lines: &[LineBox]) -> Option<LineBox> {
    let first = *lines.first()?;
    Some(lines.iter().fold(first, |a, b| LineBox {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inter() -> Font {
        let bytes = include_bytes!("../../../examples/fonts/Inter-Regular.woff2");
        Font::load(bytes).expect("Inter loads from WOFF2")
    }

    fn block(text: &str) -> TextBlock<'_> {
        TextBlock {
            text,
            size: 100.0,
            width: None,
            align: Align::Left,
            shrink: false,
        }
    }

    fn bounds(font: &Font, block: &TextBlock) -> tiny_skia::Rect {
        outline(font, block)
            .unwrap()
            .expect("draws something")
            .bounds()
    }

    #[test]
    fn rejects_files_that_are_not_fonts() {
        assert!(Font::load(b"not a font at all").is_err());
        assert!(Font::load(b"").is_err());
    }

    #[test]
    fn text_sits_on_the_baseline_at_the_origin() {
        let b = bounds(&inter(), &block("Hxh"));
        assert!(b.left() >= 0.0 && b.left() < 12.0, "{b:?}");
        // Cap height of Inter is about 0.73 em; nothing descends below 0.
        assert!(b.top() < -65.0 && b.top() > -80.0, "{b:?}");
        assert!(b.bottom() <= 1.0, "{b:?}");
    }

    #[test]
    fn line_boxes_meet_and_follow_the_alignment() {
        let font = inter();
        let wrapped = TextBlock {
            width: Some(700.0),
            align: Align::Centre,
            ..block("Rebuilding the carburettor")
        };
        let set = layout(&font, &wrapped).unwrap();
        assert_eq!(set.lines.len(), 2);
        let (first, second) = (set.lines[0], set.lines[1]);
        // One line ends where the next begins, and the baseline of the
        // first, at 0, is inside it with room for descenders below.
        assert_eq!(first.bottom, second.top);
        assert!(first.top < -90.0 && first.bottom > 20.0, "{first:?}");
        // Centred lines are centred on the origin, each as wide as itself.
        assert!((first.left + first.right).abs() < 0.01);
        assert!((second.left + second.right).abs() < 0.01);
        assert!(first.right - first.left <= 700.0);
        assert_ne!(first.right, second.right);
        // The glyphs are inside their lines.
        let ink = set.path.unwrap().bounds();
        let whole = block_box(&set.lines).unwrap();
        assert!(ink.left() >= whole.left - 1.0 && ink.right() <= whole.right + 1.0);
        assert!(ink.top() >= whole.top && ink.bottom() <= whole.bottom);
    }

    #[test]
    fn a_plate_grows_by_its_padding_and_rounds_its_corners() {
        let line = LineBox {
            left: 0.0,
            top: -80.0,
            right: 300.0,
            bottom: 20.0,
        };
        let square = plate(&[line], 10.0, 5.0, 0.0).unwrap().bounds();
        assert_eq!(
            (square.left(), square.top(), square.right(), square.bottom()),
            (-10.0, -85.0, 310.0, 25.0)
        );
        // A radius is held to half the shorter side, so the bounds stay put.
        let pill = plate(&[line], 10.0, 5.0, 1000.0).unwrap().bounds();
        assert_eq!(pill, square);
        assert!(plate(&[], 10.0, 5.0, 0.0).is_none());
    }

    #[test]
    fn empty_text_draws_nothing() {
        assert!(outline(&inter(), &block("")).unwrap().is_none());
        assert!(outline(&inter(), &block("   ")).unwrap().is_none());
    }

    #[test]
    fn alignment_moves_the_line_about_the_origin() {
        let font = inter();
        let left = bounds(&font, &block("Float bowl"));
        let centre = bounds(
            &font,
            &TextBlock {
                align: Align::Centre,
                ..block("Float bowl")
            },
        );
        let right = bounds(
            &font,
            &TextBlock {
                align: Align::Right,
                ..block("Float bowl")
            },
        );
        assert!((centre.left() + centre.right()).abs() < 12.0, "{centre:?}");
        assert!(right.right() <= 0.5 && right.right() > -12.0, "{right:?}");
        assert!((left.width() - right.width()).abs() < 0.01);
    }

    #[test]
    fn size_scales_everything() {
        let font = inter();
        let small = bounds(&font, &block("Scale"));
        let large = bounds(
            &font,
            &TextBlock {
                size: 200.0,
                ..block("Scale")
            },
        );
        assert!((large.width() / small.width() - 2.0).abs() < 1e-3);
    }

    #[test]
    fn width_wraps_at_word_boundaries() {
        let font = inter();
        let one = bounds(&font, &block("Rebuilding the carburettor"));
        let wrapped = bounds(
            &font,
            &TextBlock {
                width: Some(700.0),
                ..block("Rebuilding the carburettor")
            },
        );
        assert!(one.width() > 700.0);
        assert!(wrapped.width() <= 700.0, "{wrapped:?}");
        assert!(wrapped.height() > one.height() * 1.8, "{wrapped:?}");
    }

    #[test]
    fn shrink_keeps_one_line_and_never_grows() {
        let font = inter();
        let text = "Rebuilding the carburettor";
        let natural = bounds(&font, &block(text));
        let shrunk = bounds(
            &font,
            &TextBlock {
                width: Some(600.0),
                shrink: true,
                ..block(text)
            },
        );
        assert!(
            shrunk.width() <= 600.0 && shrunk.width() > 580.0,
            "{shrunk:?}"
        );
        assert!(shrunk.height() < natural.height());
        let roomy = bounds(
            &font,
            &TextBlock {
                width: Some(5000.0),
                shrink: true,
                ..block(text)
            },
        );
        assert_eq!(roomy, natural);
    }

    #[test]
    fn mixed_direction_text_is_laid_out_in_visual_order() {
        let font = inter();
        let face = font.face().unwrap();
        let ids = |line: &Line| line.glyphs.iter().map(|g| g.0).collect::<Vec<_>>();
        let latin = ids(&shape(&face, "abc", Level::ltr()));
        // Hebrew first makes the paragraph right to left: the Latin word,
        // though later in the text, is drawn at the left.
        let text = "\u{5d0}\u{5d1} abc";
        assert_eq!(base_level(text), Level::rtl());
        let mixed = shape(&face, text, base_level(text));
        assert_eq!(ids(&mixed)[..3], latin[..]);
        let xs: Vec<i32> = mixed.glyphs.iter().map(|g| g.1).collect();
        assert!(xs.windows(2).all(|w| w[0] <= w[1]), "{xs:?}");
        // The same characters, Latin first, keep the Latin word at the left
        // too, with the Hebrew run reversed after it.
        let ltr = shape(&face, "abc \u{5d0}\u{5d1}", Level::ltr());
        assert_eq!(ids(&ltr)[..3], latin[..]);
        assert_eq!(ltr.advance, mixed.advance);
    }
}
