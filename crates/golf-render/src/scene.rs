//! A document prepared for rendering at one output size, and the walk that
//! draws a frame of it.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::str::FromStr;

use golf_core::{
    Diagnostic, Document, Element, ElementKind, Entry, Phase, Rational, ResolvedAnimation, Timeline,
};
use tiny_skia::{FillRule, Path, Rect, Transform};

use crate::colour::ColourSpace;
use crate::image::Image;
use crate::surface::{BlendMode, Paint, Surface};
use crate::svg;
use crate::text::{self, Align, Font, TextBlock};

/// Why a document could not be rendered.
#[derive(Debug)]
pub enum RenderError {
    /// An image could not be loaded or decoded.
    Image { src: String, message: String },
    /// The document's timing is invalid; `golf check` reports the details.
    Timing(Diagnostic),
    /// A font could not be read or decoded.
    Font { src: String, message: String },
    /// The document lacks something the renderer needs.
    Document(String),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenderError::Image { src, message } => write!(f, "image `{src}`: {message}"),
            RenderError::Timing(d) => write!(f, "{d}"),
            RenderError::Font { src, message } => write!(f, "font `{src}`: {message}"),
            RenderError::Document(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for RenderError {}

/// What to render a document for.
#[derive(Clone, Debug)]
pub struct SceneOptions {
    /// Output size in pixels: the video's display resolution.
    pub width: u32,
    pub height: u32,
    /// The viewer's language. `None` uses the document's default language.
    pub lang: Option<String>,
}

/// A document ready to render at one output size and language: the matching
/// aspect variant and language overrides applied, and its fonts loaded.
pub struct Scene {
    doc: Document,
    fonts: BTreeMap<String, Font>,
    /// Decoded images by the `src` that names them.
    images: BTreeMap<String, Image>,
    space: ColourSpace,
    lang: String,
    width: u32,
    height: u32,
    /// Maps canvas units to output pixels.
    canvas: Transform,
    canvas_size: (f32, f32),
    variant: Option<String>,
}

/// One frame's view of the timeline.
struct Frame<'a> {
    entries: HashMap<*const Element, &'a Entry<'a>>,
    time: Rational,
}

impl Scene {
    /// Prepares a document. `load` reads a resource by the relative path
    /// written in the document, such as `fonts/Inter-Bold.woff2`.
    pub fn new(
        doc: &Document,
        options: &SceneOptions,
        load: &dyn Fn(&str) -> std::io::Result<Vec<u8>>,
    ) -> Result<Scene, RenderError> {
        if options.width == 0 || options.height == 0 {
            return Err(RenderError::Document("the output size is zero".into()));
        }
        let mut doc = doc.clone();
        let mut variant = None;
        let aspect = doc
            .variant_for(options.width.into(), options.height.into())
            .and_then(|v| v.aspect.clone());
        if let Some(aspect) = aspect {
            doc = doc
                .with_variant(&aspect)
                .map_err(|e| RenderError::Document(e.to_string()))?;
            variant = Some(aspect);
        }
        let lang = options
            .lang
            .clone()
            .or_else(|| doc.lang().map(str::to_string))
            .unwrap_or_default();
        doc = doc
            .with_language(&lang)
            .map_err(|e| RenderError::Document(e.to_string()))?;

        Timeline::build(&doc).map_err(RenderError::Timing)?;

        let (cw, ch) = doc
            .canvas_size()
            .filter(|(w, h)| *w > 0.0 && *h > 0.0)
            .map(|(w, h)| (w as f32, h as f32))
            .ok_or_else(|| RenderError::Document("the document has no usable <canvas>".into()))?;
        let (w, h) = (options.width as f32, options.height as f32);
        let fit = doc.canvas.as_ref().and_then(|c| c.attr("fit"));
        let (sx, sy) = match fit {
            Some("stretch") => (w / cw, h / ch),
            Some("cover") => {
                let s = (w / cw).max(h / ch);
                (s, s)
            }
            _ => {
                let s = (w / cw).min(h / ch);
                (s, s)
            }
        };
        let canvas =
            Transform::from_row(sx, 0.0, 0.0, sy, (w - cw * sx) / 2.0, (h - ch * sy) / 2.0);

        let mut fonts = BTreeMap::new();
        for font in &doc.fonts {
            let (Some(id), Some(src)) = (font.id(), font.attr("src")) else {
                continue;
            };
            let failed = |message: String| RenderError::Font {
                src: src.to_string(),
                message,
            };
            let bytes = load(src).map_err(|e| failed(e.to_string()))?;
            fonts.insert(id.to_string(), Font::load(&bytes).map_err(failed)?);
        }

        let space = ColourSpace::of(&doc);
        let mut images = BTreeMap::new();
        let mut sources = Vec::new();
        for e in doc.defs.iter().chain(&doc.layers) {
            image_sources(e, &mut sources);
        }
        for src in sources {
            if images.contains_key(&src) {
                continue;
            }
            let failed = |message: String| RenderError::Image {
                src: src.clone(),
                message,
            };
            let bytes = load(&src).map_err(|e| failed(e.to_string()))?;
            let image = Image::decode(&bytes, space).map_err(failed)?;
            images.insert(src, image);
        }

        Ok(Scene {
            doc,
            fonts,
            images,
            space,
            lang,
            width: options.width,
            height: options.height,
            canvas,
            canvas_size: (cw, ch),
            variant,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The aspect of the `<variant>` in use, when the output size matched one.
    pub fn variant(&self) -> Option<&str> {
        self.variant.as_deref()
    }

    /// The document as rendered, with variant and language overrides applied.
    pub fn document(&self) -> &Document {
        &self.doc
    }

    /// The colour space the document declares: what the output of
    /// [`Scene::render`] must be encoded for, and what a backdrop is in.
    pub fn colour_space(&self) -> ColourSpace {
        self.space
    }

    /// Whether the document uses a blend mode other than `normal`, and so
    /// must be rendered onto the video with [`Scene::render_onto`] to look
    /// right. Without one, compositing the result of [`Scene::render`] over
    /// the video gives the same picture for less work.
    pub fn needs_backdrop(&self) -> bool {
        fn blends(e: &Element) -> bool {
            e.attr("blend").is_some_and(|b| b.trim() != "normal")
                || e.animations.iter().any(|a| a.attr("attr") == Some("blend"))
                || e.children.iter().any(blends)
        }
        let doc = &self.doc;
        doc.styles
            .iter()
            .chain(&doc.defs)
            .chain(&doc.layers)
            .any(blends)
    }

    /// Renders the overlay for the frame with this presentation timestamp,
    /// in seconds of media time, onto a transparent surface.
    ///
    /// Blend modes other than `normal` need to see the video: use
    /// [`Scene::render_onto`] with the frame as the backdrop for those.
    pub fn render(&self, pts: Rational) -> Result<Surface, RenderError> {
        let mut target = Surface::new(self.width, self.height);
        self.render_onto(pts, &mut target)?;
        Ok(target)
    }

    /// Renders the overlay for one frame onto `target`, which may already
    /// hold the video frame (see [`Surface::from_rgb`]) and must be the
    /// scene's size.
    pub fn render_onto(&self, pts: Rational, target: &mut Surface) -> Result<(), RenderError> {
        if (target.width(), target.height()) != (self.width, self.height) {
            return Err(RenderError::Document(format!(
                "the target is {}x{}, but the scene is {}x{}",
                target.width(),
                target.height(),
                self.width,
                self.height
            )));
        }
        let timeline = Timeline::build(&self.doc).map_err(RenderError::Timing)?;
        let frame = Frame {
            entries: timeline
                .entries()
                .iter()
                .map(|e| (std::ptr::from_ref(e.element), e))
                .collect(),
            time: timeline.document_time(pts),
        };
        for entry in timeline.entries().iter().filter(|e| e.depth == 0) {
            self.element(&frame, entry.element, self.canvas, target)?;
        }
        Ok(())
    }

    /// An attribute's value this frame: the element's own, else its style's,
    /// then overridden by whichever animation of it started most recently.
    fn value(&self, frame: &Frame, e: &Element, name: &str) -> Option<String> {
        let mut value = e
            .attr(name)
            .or_else(|| {
                let style = e.attr("style")?;
                self.doc
                    .styles
                    .iter()
                    .find(|s| s.id() == Some(style))?
                    .attr(name)
            })
            .map(str::to_string);
        if let Some(entry) = frame.entries.get(&std::ptr::from_ref(e)) {
            for animation in entry.animations.iter().filter(|a| a.attr == name) {
                if let Some(animated) = sample(animation, frame.time, value.as_deref()) {
                    value = Some(animated);
                }
            }
        }
        value
    }

    fn number(&self, frame: &Frame, e: &Element, name: &str) -> Option<f32> {
        self.value(frame, e, name)?.trim().parse().ok()
    }

    /// The point an `anchor` names, in canvas units: `region:point`, then
    /// optionally an offset as two numbers.
    fn anchor(&self, anchor: &str) -> Option<(f32, f32)> {
        let mut parts = anchor.split([' ', ',']).filter(|p| !p.is_empty());
        let (region, point) = parts.next()?.split_once(':')?;
        let mut offset = || parts.next().and_then(|v| v.parse::<f32>().ok());
        let (dx, dy) = (offset().unwrap_or(0.0), offset().unwrap_or(0.0));
        let (cw, ch) = self.canvas_size;
        let inset = |fraction: f32| {
            let m = (1.0 - fraction) / 2.0;
            (cw * m, ch * m, cw * fraction, ch * fraction)
        };
        let (x, y, w, h) = match region {
            "action-safe" => inset(0.93),
            "title-safe" => inset(0.90),
            id => {
                let r = self.doc.regions().iter().find(|r| r.id() == Some(id))?;
                let n = |name| r.attr(name).and_then(|v| v.trim().parse::<f32>().ok());
                (n("x")?, n("y")?, n("width")?, n("height")?)
            }
        };
        let px = match point {
            "top-left" | "left" | "bottom-left" => x,
            "top" | "centre" | "bottom" => x + w / 2.0,
            "top-right" | "right" | "bottom-right" => x + w,
            _ => return None,
        };
        let py = match point {
            "top-left" | "top" | "top-right" => y,
            "left" | "centre" | "right" => y + h / 2.0,
            "bottom-left" | "bottom" | "bottom-right" => y + h,
            _ => return None,
        };
        Some((px + dx, py + dy))
    }

    fn element(
        &self,
        frame: &Frame,
        e: &Element,
        parent: Transform,
        target: &mut Surface,
    ) -> Result<(), RenderError> {
        // Elements reached through <use> are not on the timeline: they are
        // always visible while the <use> is.
        if let Some(entry) = frame.entries.get(&std::ptr::from_ref(e)) {
            if !entry.interval.contains(frame.time) {
                return Ok(());
            }
        }
        let opacity = self
            .number(frame, e, "opacity")
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
        if opacity <= 0.0 {
            return Ok(());
        }

        // An anchor moves the element's origin to a point on a region. For
        // an item inside a layer that point is taken in the coordinates the
        // item is already in, so anchors add up down the tree.
        let mut ts = parent;
        if let Some((x, y)) = self.value(frame, e, "anchor").and_then(|a| self.anchor(&a)) {
            ts = ts.pre_translate(x, y);
        }
        if let Some(local) = self
            .value(frame, e, "transform")
            .and_then(|t| svg::transform(&t))
        {
            let origin = self.value(frame, e, "origin").and_then(|o| {
                if o.trim() == "centre" {
                    let b = self.bounds(frame, e)?;
                    return Some(((b.left() + b.right()) / 2.0, (b.top() + b.bottom()) / 2.0));
                }
                let mut parts = o.split([' ', ',']).filter(|p| !p.is_empty());
                let x: f32 = parts.next()?.parse().ok()?;
                let y: f32 = parts.next()?.parse().ok()?;
                Some((x, y))
            });
            ts = match origin {
                Some((x, y)) => ts
                    .pre_translate(x, y)
                    .pre_concat(local)
                    .pre_translate(-x, -y),
                None => ts.pre_concat(local),
            };
        }

        let filter = self
            .value(frame, e, "filter")
            .and_then(|f| Filter::parse(&f));
        let blend = self
            .value(frame, e, "blend")
            .and_then(|b| BlendMode::parse(&b))
            .unwrap_or(BlendMode::Normal);
        if opacity >= 1.0 && filter.is_none() && blend == BlendMode::Normal {
            return self.content(frame, e, ts, target);
        }

        // Opacity and filters apply to the element as a whole, so draw it on
        // its own surface first.
        let mut own = Surface::new(self.width, self.height);
        self.content(frame, e, ts, &mut own)?;
        let (sx, sy) = self.canvas.get_scale();
        match filter {
            None => target.blend(&own, opacity, blend),
            Some(Filter::Blur { radius }) => {
                own.gaussian_blur(radius / 2.0 * sx, radius / 2.0 * sy);
                target.blend(&own, opacity, blend);
            }
            Some(Filter::Shadow {
                dx,
                dy,
                blur,
                colour,
            }) => {
                let mut shadow = Surface::new(self.width, self.height);
                let offset = ((dx * sx).round() as i64, (dy * sy).round() as i64);
                let tint = self.space.graphics8(colour);
                shadow.draw_offset(&own, 1.0, offset.0, offset.1, Some(tint));
                shadow.gaussian_blur(blur / 2.0 * sx, blur / 2.0 * sy);
                shadow.draw(&own, 1.0);
                target.blend(&shadow, opacity, blend);
            }
        }
        Ok(())
    }

    fn content(
        &self,
        frame: &Frame,
        e: &Element,
        ts: Transform,
        target: &mut Surface,
    ) -> Result<(), RenderError> {
        let n = |name: &str| self.number(frame, e, name);
        match e.kind {
            ElementKind::Layer | ElementKind::Group => {
                for child in &e.children {
                    self.element(frame, child, ts, target)?;
                }
            }
            ElementKind::Text => self.text(frame, e, ts, target)?,
            ElementKind::Svg => {
                let size = n("width").zip(n("height"));
                let ctx = svg::Context {
                    space: self.space,
                    root: e,
                    defs: &self.doc.defs,
                };
                svg::draw(
                    &ctx,
                    n("x").unwrap_or(0.0),
                    n("y").unwrap_or(0.0),
                    size,
                    ts,
                    target,
                );
            }
            ElementKind::Image => {
                if let Some((image, rect)) = self.image(frame, e) {
                    // Map the image's pixels onto its rectangle.
                    let ts = ts.pre_translate(rect.x(), rect.y()).pre_scale(
                        rect.width() / image.width() as f32,
                        rect.height() / image.height() as f32,
                    );
                    target.draw_image(image, ts, 1.0);
                }
            }
            ElementKind::Use => {
                if let Some(def) = self.definition(e) {
                    let ts = ts.pre_translate(n("x").unwrap_or(0.0), n("y").unwrap_or(0.0));
                    self.element(frame, def, ts, target)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// An `<image>`'s picture and the rectangle it fills. A missing `width`
    /// or `height` follows from the other and the picture's shape; with
    /// neither, one image pixel is one canvas unit.
    fn image(&self, frame: &Frame, e: &Element) -> Option<(&Image, Rect)> {
        let image = self.images.get(e.attr("src")?)?;
        let n = |name: &str| self.number(frame, e, name);
        let (iw, ih) = (image.width() as f32, image.height() as f32);
        let (w, h) = match (n("width"), n("height")) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w * ih / iw),
            (None, Some(h)) => (h * iw / ih, h),
            (None, None) => (iw, ih),
        };
        let rect = Rect::from_xywh(n("x").unwrap_or(0.0), n("y").unwrap_or(0.0), w, h)?;
        Some((image, rect))
    }

    /// The outline of a `<text>` this frame, relative to its origin, with
    /// the id of its font.
    fn text_path(&self, frame: &Frame, e: &Element) -> Result<Option<Path>, RenderError> {
        let Some(content) = self.doc.text_of(e, &self.lang) else {
            return Ok(None);
        };
        let missing = |what: &str| {
            RenderError::Document(format!(
                "{}: <text> has no {what}, on itself or through its style",
                e.pos
            ))
        };
        let font_id = self
            .value(frame, e, "font")
            .ok_or_else(|| missing("`font`"))?;
        let font = self
            .fonts
            .get(&font_id)
            .ok_or_else(|| RenderError::Document(format!("{}: no font `{font_id}`", e.pos)))?;
        let size = self
            .number(frame, e, "size")
            .ok_or_else(|| missing("`size`"))?;
        let block = TextBlock {
            text: content,
            size,
            width: self.number(frame, e, "width"),
            align: match self.value(frame, e, "align").as_deref() {
                Some("centre") => Align::Centre,
                Some("right") => Align::Right,
                _ => Align::Left,
            },
            shrink: self.value(frame, e, "fit").as_deref() == Some("shrink"),
        };
        text::outline(font, &block).map_err(|message| RenderError::Font {
            src: font_id.clone(),
            message,
        })
    }

    /// The box around what an element draws, in its own coordinates,
    /// before its `transform`: what `origin="centre"` pivots on.
    fn bounds(&self, frame: &Frame, e: &Element) -> Option<Rect> {
        let n = |name: &str| self.number(frame, e, name).unwrap_or(0.0);
        match e.kind {
            ElementKind::Text => {
                let path = self.text_path(frame, e).ok()??;
                path.bounds()
                    .transform(Transform::from_translate(n("x"), n("y")))
            }
            ElementKind::Svg => {
                let size = self
                    .number(frame, e, "width")
                    .zip(self.number(frame, e, "height"));
                let (w, h) = size.or_else(|| {
                    let vb = svgtypes::ViewBox::from_str(e.attr("viewBox")?).ok()?;
                    Some((vb.w as f32, vb.h as f32))
                })?;
                Rect::from_xywh(n("x"), n("y"), w, h)
            }
            ElementKind::Image => self.image(frame, e).map(|(_, rect)| rect),
            ElementKind::Use => {
                let def = self.definition(e)?;
                self.bounds(frame, def)?
                    .transform(Transform::from_translate(n("x"), n("y")))
            }
            ElementKind::Layer | ElementKind::Group => e
                .children
                .iter()
                .filter_map(|child| {
                    // A child's box as its parent sees it: moved by the
                    // child's own anchor and transform.
                    let b = self.bounds(frame, child)?;
                    let mut ts = Transform::identity();
                    if let Some((x, y)) = child.attr("anchor").and_then(|a| self.anchor(a)) {
                        ts = ts.pre_translate(x, y);
                    }
                    if let Some(local) = self
                        .value(frame, child, "transform")
                        .and_then(|t| svg::transform(&t))
                    {
                        ts = ts.pre_concat(local);
                    }
                    b.transform(ts)
                })
                .reduce(|a, b| {
                    Rect::from_ltrb(
                        a.left().min(b.left()),
                        a.top().min(b.top()),
                        a.right().max(b.right()),
                        a.bottom().max(b.bottom()),
                    )
                    .unwrap_or(a)
                }),
            _ => None,
        }
    }

    /// The definition a `<use>` refers to.
    fn definition(&self, e: &Element) -> Option<&Element> {
        let id = e.attr("href")?.strip_prefix('#')?;
        self.doc.defs.iter().find(|d| d.id() == Some(id))
    }

    fn text(
        &self,
        frame: &Frame,
        e: &Element,
        ts: Transform,
        target: &mut Surface,
    ) -> Result<(), RenderError> {
        let Some(path) = self.text_path(frame, e)? else {
            return Ok(());
        };
        let fill = self
            .value(frame, e, "fill")
            .and_then(|c| svg::colour(&c))
            .unwrap_or([0, 0, 0, 255]);
        let x = self.number(frame, e, "x").unwrap_or(0.0);
        let y = self.number(frame, e, "y").unwrap_or(0.0);
        let paint = Paint::Solid(self.space.graphics8(fill));
        target.fill_path(&path, ts.pre_translate(x, y), &paint, FillRule::Winding);
        Ok(())
    }
}

/// Collects the `src` of every `<image>` under `e`.
fn image_sources(e: &Element, out: &mut Vec<String>) {
    if e.kind == ElementKind::Image {
        if let Some(src) = e.attr("src") {
            out.push(src.to_string());
        }
    }
    for child in &e.children {
        image_sources(child, out);
    }
}

/// The two filters GOLF defines. Lengths are in canvas units.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Filter {
    Shadow {
        dx: f32,
        dy: f32,
        blur: f32,
        colour: [u8; 4],
    },
    Blur {
        radius: f32,
    },
}

impl Filter {
    fn parse(text: &str) -> Option<Filter> {
        let text = text.trim();
        if let Some(args) = text.strip_prefix("blur(").and_then(|a| a.strip_suffix(')')) {
            let radius: f32 = args.trim().parse().ok()?;
            return (radius >= 0.0).then_some(Filter::Blur { radius });
        }
        let args = text.strip_prefix("shadow(")?.strip_suffix(')')?;
        // The colour comes last and may itself contain commas, as rgb() does.
        let mut parts = args.splitn(4, ',');
        let mut next = || parts.next()?.trim().parse::<f32>().ok();
        let (dx, dy, blur) = (next()?, next()?, next()?);
        let colour = svg::colour(parts.next()?)?;
        (blur >= 0.0).then_some(Filter::Shadow {
            dx,
            dy,
            blur,
            colour,
        })
    }
}

/// The animated value of an attribute, or `None` while the animation has not
/// started. `base` is the value the attribute has without this animation.
fn sample(animation: &ResolvedAnimation, time: Rational, base: Option<&str>) -> Option<String> {
    match animation.phase(time) {
        Phase::Before => None,
        Phase::After => animation.points.last()?.value.map(str::to_string),
        Phase::Active { segment, eased, .. } => {
            let from = animation.points[segment].value.or(base)?;
            let to = animation.points[segment + 1].value?;
            Some(interpolate(from, to, eased))
        }
    }
}

/// Interpolates two attribute values: numbers, and transform lists made of
/// the same functions, are blended; anything else holds `from` until the end.
fn interpolate(from: &str, to: &str, t: f64) -> String {
    let lerp = |a: f64, b: f64| a + (b - a) * t;
    if let (Ok(a), Ok(b)) = (from.trim().parse::<f64>(), to.trim().parse::<f64>()) {
        return lerp(a, b).to_string();
    }
    if let (Some(a), Some(b)) = (functions(from), functions(to)) {
        let same_shape = a.len() == b.len()
            && a.iter()
                .zip(&b)
                .all(|(x, y)| x.0 == y.0 && x.1.len() == y.1.len());
        if same_shape {
            return a
                .iter()
                .zip(&b)
                .map(|((name, x), (_, y))| {
                    let args: Vec<String> = x
                        .iter()
                        .zip(y)
                        .map(|(p, q)| lerp(*p, *q).to_string())
                        .collect();
                    format!("{name}({})", args.join(", "))
                })
                .collect::<Vec<_>>()
                .join(" ");
        }
    }
    if t >= 1.0 { to } else { from }.to_string()
}

/// Splits `translate(10, 0) scale(2)` into names and numeric arguments.
fn functions(text: &str) -> Option<Vec<(&str, Vec<f64>)>> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let open = rest.find('(')?;
        let close = rest.find(')')?;
        let name = rest[..open].trim();
        let args = rest[open + 1..close]
            .split([',', ' '])
            .filter(|a| !a.is_empty())
            .map(|a| a.parse::<f64>().ok())
            .collect::<Option<Vec<_>>>()?;
        out.push((name, args));
        rest = rest[close + 1..].trim_start_matches([' ', ',']);
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_numbers_and_matching_transforms() {
        assert_eq!(interpolate("0", "1", 0.25), "0.25");
        assert_eq!(
            interpolate("translate(-1000, 0)", "translate(0, 0)", 0.5),
            "translate(-500, 0)"
        );
        assert_eq!(
            interpolate("translate(0,0) scale(1)", "translate(10,20) scale(3)", 0.5),
            "translate(5, 10) scale(2)"
        );
        // Different shapes cannot be blended: hold the start value.
        assert_eq!(interpolate("rotate(10)", "scale(2)", 0.5), "rotate(10)");
        assert_eq!(interpolate("#fff", "#000", 0.5), "#fff");
    }

    #[test]
    fn parses_the_two_filters() {
        assert_eq!(
            Filter::parse("shadow(0, 4, 12, #00000099)"),
            Some(Filter::Shadow {
                dx: 0.0,
                dy: 4.0,
                blur: 12.0,
                colour: [0, 0, 0, 0x99]
            })
        );
        assert_eq!(
            Filter::parse("shadow(1,2,3,rgb(255, 0, 0))"),
            Some(Filter::Shadow {
                dx: 1.0,
                dy: 2.0,
                blur: 3.0,
                colour: [255, 0, 0, 255]
            })
        );
        assert_eq!(Filter::parse("blur(8)"), Some(Filter::Blur { radius: 8.0 }));
        assert_eq!(Filter::parse("glow(3)"), None);
        assert_eq!(Filter::parse("blur(-1)"), None);
    }
}
