//! A document prepared for rendering at one output size, and the walk that
//! draws a frame of it.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::str::FromStr;

use golf_core::{
    Diagnostic, Document, Element, ElementKind, Entry, Filter, Phase, Rational, ResolvedAnimation,
    Timeline,
};
use tiny_skia::{FillRule, Rect, Transform};

use crate::colour::ColourSpace;
use crate::image::Image;
use crate::project::Projection;
use crate::surface::{BlendMode, Bounds, Paint, Surface};
use crate::svg;
use crate::text::{self, Align, Font, TextBlock};

mod plan;

pub use plan::{blur_kernel, blur_passes, Node, Pixels, Plan, PlanFilter, PlanOptions, Tile};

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

/// Somewhere on a frame that a viewer can follow a link from: the box round
/// what a linked item draws, the plate behind its text included, carried
/// through its transforms.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkArea {
    /// The `link` attribute as written. [`golf_core::Link::parse`] reads it.
    pub link: String,
    /// What to call the link for a viewer who cannot see it: the item's
    /// `alt`, or its text.
    pub label: Option<String>,
    /// The corners of the area in output pixels, in order round its edge. It
    /// is a rectangle unless the item is rotated or skewed.
    pub corners: [(f32, f32); 4],
    /// Which element of the scene's document the link is on.
    item: usize,
}

impl LinkArea {
    /// Whether a point of the output, in pixels, is inside the area.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        // Inside a convex shape, a point is on the same side of every edge.
        let side = |i: usize| {
            let (ax, ay) = self.corners[i];
            let (bx, by) = self.corners[(i + 1) % 4];
            (bx - ax) * (y - ay) - (by - ay) * (x - ax)
        };
        let sides = [side(0), side(1), side(2), side(3)];
        sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0)
    }
}

/// A document ready to render at one output size and language: the matching
/// aspect variant and language overrides applied, and its fonts loaded.
pub struct Scene {
    doc: Document,
    fonts: Rc<BTreeMap<String, Font>>,
    /// Decoded images by the `src` that names them.
    images: Rc<BTreeMap<String, Image>>,
    space: ColourSpace,
    lang: String,
    width: u32,
    height: u32,
    /// Maps canvas units to output pixels.
    canvas: Transform,
    canvas_size: (f32, f32),
    variant: Option<String>,
    /// Work kept from one frame to the next. None of it changes what is
    /// drawn, only how long drawing takes.
    cache: RefCell<Cache>,
    /// Surfaces of the scene's size that are free to draw on, kept to be
    /// used again: making one means clearing every pixel of it.
    scratch: RefCell<Vec<Surface>>,
    /// The elements drawn with their `hoverStyle`: the link the viewer is
    /// pointing at and what is inside it, by address.
    hot: RefCell<HashSet<usize>>,
    /// How much larger than the canvas's own scale the picture is being
    /// drawn: 1, except inside a pinned element, which is drawn flat at
    /// the size its pin needs.
    zoom: Cell<f32>,
}

#[derive(Default)]
struct Cache {
    /// Counts frames, to tell which kept drawings are in use.
    frame: u64,
    /// For each element drawn straight onto the frame, its
    /// [`Scene::content_key`] last time. One that comes out the same twice
    /// running is worth keeping a drawing of.
    settled: HashMap<*const Element, u64>,
    /// Text outlines by what they were set from.
    outlines: HashMap<OutlineKey, Rc<text::Layout>>,
    /// Elements drawn on their own (for opacity, a filter or a blend mode),
    /// as they came out, for as long as nothing in them changes.
    composites: HashMap<*const Element, Composite>,
    /// The tiles of the last frame planned ([`Scene::plan`]), by key, with
    /// the frame each was last used in. A key whose drawing came out empty
    /// is kept too, as nothing.
    tiles: HashMap<u64, (Option<Rc<Tile>>, u64)>,
}

/// Everything that decides a text outline.
#[derive(PartialEq, Eq, Hash)]
struct OutlineKey {
    font: String,
    text: String,
    size: u32,
    width: Option<u32>,
    align: u8,
    shrink: bool,
}

/// An element as drawn on its own, before its opacity and blend mode.
struct Composite {
    /// [`Scene::content_key`] of the frame it was drawn for.
    key: u64,
    /// The pixels, copied from the rectangle they occupied.
    bounds: Option<Bounds>,
    px: Vec<[f32; 4]>,
    /// The last frame that used it.
    used: u64,
}

/// Outlines kept before the cache is emptied: an animated `size` makes a
/// new outline every frame.
const MAX_OUTLINES: usize = 512;

/// One frame's view of the timeline.
struct Frame<'a> {
    entries: HashMap<*const Element, &'a Entry<'a>>,
    time: Rational,
}

impl<'a> Frame<'a> {
    fn new(timeline: &'a Timeline<'a>, pts: Rational) -> Frame<'a> {
        Frame {
            entries: timeline
                .entries()
                .iter()
                .map(|e| (std::ptr::from_ref(e.element), e))
                .collect(),
            time: timeline.document_time(pts),
        }
    }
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
            fonts: Rc::new(fonts),
            images: Rc::new(images),
            space,
            lang,
            width: options.width,
            height: options.height,
            canvas,
            canvas_size: (cw, ch),
            variant,
            cache: RefCell::default(),
            scratch: RefCell::default(),
            hot: RefCell::default(),
            zoom: Cell::new(1.0),
        })
    }

    /// This scene for the document as a live update left it: the same size,
    /// language, fonts and images, and `doc` in place of
    /// [`Scene::document`]. Nothing drawn so far is kept.
    pub fn with_document(&self, doc: Document) -> Result<Scene, RenderError> {
        Timeline::build(&doc).map_err(RenderError::Timing)?;
        let mut sources = Vec::new();
        for e in doc.defs.iter().chain(&doc.layers) {
            image_sources(e, &mut sources);
        }
        if let Some(src) = sources.into_iter().find(|s| !self.images.contains_key(s)) {
            return Err(RenderError::Image {
                src,
                message: "the scene was not prepared with this image".into(),
            });
        }
        Ok(Scene {
            doc,
            fonts: Rc::clone(&self.fonts),
            images: Rc::clone(&self.images),
            space: self.space,
            lang: self.lang.clone(),
            width: self.width,
            height: self.height,
            canvas: self.canvas,
            canvas_size: self.canvas_size,
            variant: self.variant.clone(),
            cache: RefCell::default(),
            scratch: RefCell::new(self.scratch.take()),
            hot: RefCell::default(),
            zoom: Cell::new(1.0),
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

    /// Whether the document uses a blend mode other than `normal` or the
    /// `backdrop` filter, and so must be rendered onto the video with
    /// [`Scene::render_onto`] to look right. Without either, compositing the
    /// result of [`Scene::render`] over the video gives the same picture for
    /// less work.
    pub fn needs_backdrop(&self) -> bool {
        fn blends(e: &Element) -> bool {
            e.attr("blend").is_some_and(|b| b.trim() != "normal")
                || e.animations.iter().any(|a| a.attr("attr") == Some("blend"))
                || names_backdrop(e)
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
        let frame = Frame::new(&timeline, pts);
        self.cache.borrow_mut().frame += 1;
        for entry in timeline.entries().iter().filter(|e| e.depth == 0) {
            self.element(&frame, entry.element, self.canvas, target, None)?;
        }
        Ok(())
    }

    /// The links a viewer can follow on the frame with this presentation
    /// timestamp, in paint order: the last one that holds a point is the one
    /// on top there. An item is followed only while it is on screen and its
    /// opacity, and that of everything it is inside, is above zero.
    ///
    /// The areas are those of the items as they are drawn with nothing
    /// pointed at, so a `hoverStyle` that moves or resizes an item does not
    /// move the area out from under the pointer.
    pub fn links(&self, pts: Rational) -> Result<Vec<LinkArea>, RenderError> {
        let timeline = Timeline::build(&self.doc).map_err(RenderError::Timing)?;
        let frame = Frame::new(&timeline, pts);
        let hot = self.hot.take();
        let mut found = Vec::new();
        let canvas = Projection::from_affine(self.canvas);
        for entry in timeline.entries().iter().filter(|e| e.depth == 0) {
            self.collect_links(&frame, entry.element, &canvas, &mut found);
        }
        self.hot.replace(hot);
        Ok(found)
    }

    /// Says which link the viewer is pointing at or has the focus on, or
    /// that there is none. Until it is called again, that link's item and
    /// everything inside it that is not a link of its own are drawn with
    /// their `hoverStyle`. It is part of what a frame is: [`Scene::frame_key`]
    /// changes with it.
    pub fn hover(&self, area: Option<&LinkArea>) {
        let mut hot = HashSet::new();
        if let Some(area) = area {
            fn find(e: &Element, item: usize) -> Option<&Element> {
                if std::ptr::from_ref(e) as usize == item {
                    return Some(e);
                }
                e.children.iter().find_map(|child| find(child, item))
            }
            fn mark(e: &Element, hot: &mut HashSet<usize>) {
                hot.insert(std::ptr::from_ref(e) as usize);
                for child in e.children.iter().filter(|c| c.attr("link").is_none()) {
                    mark(child, hot);
                }
            }
            if let Some(e) = self.doc.layers.iter().find_map(|l| find(l, area.item)) {
                mark(e, &mut hot);
            }
        }
        self.hot.replace(hot);
    }

    /// The style an element names with `style`.
    fn style(&self, e: &Element) -> Option<&Element> {
        let id = e.attr("style")?;
        self.doc.styles.iter().find(|s| s.id() == Some(id))
    }

    /// The style an element is drawn with while it is pointed at: the one
    /// its `hoverStyle` names, or its style's `hoverStyle` does.
    fn hover_style(&self, e: &Element) -> Option<&Element> {
        let id = e
            .attr("hoverStyle")
            .or_else(|| self.style(e)?.attr("hoverStyle"))?;
        self.doc.styles.iter().find(|s| s.id() == Some(id))
    }

    fn is_hot(&self, e: &Element) -> bool {
        self.hot
            .borrow()
            .contains(&(std::ptr::from_ref(e) as usize))
    }

    /// The link on top at a point of the output, in pixels, if there is one.
    pub fn link_at(&self, pts: Rational, x: f32, y: f32) -> Result<Option<LinkArea>, RenderError> {
        Ok(self
            .links(pts)?
            .into_iter()
            .rev()
            .find(|area| area.contains(x, y)))
    }

    fn collect_links(
        &self,
        frame: &Frame,
        e: &Element,
        // Takes the coordinates the element is in to output pixels.
        parent: &Projection,
        found: &mut Vec<LinkArea>,
    ) {
        let Some(entry) = frame.entries.get(&std::ptr::from_ref(e)) else {
            return;
        };
        let opacity = self.number(frame, e, "opacity").unwrap_or(1.0);
        if !entry.interval.contains(frame.time) || opacity <= 0.0 {
            return;
        }
        // A pinned element is followed from where its box is pinned; any
        // other, from the box round what it draws.
        let (ts, area) = match self.pin(frame, e) {
            Some(points) => {
                let Some(rect) = self.pin_rect(frame, e) else {
                    return;
                };
                let Some(pin) = Projection::pin(rect, points) else {
                    return;
                };
                let [x, y, w, h] = rect.map(|v| v as f32);
                (pin.then(parent), Rect::from_xywh(x, y, w, h))
            }
            None => {
                let local = self.placed(frame, e, Transform::identity());
                let ts = Projection::from_affine(local).then(parent);
                (ts, self.extent(frame, e, true))
            }
        };
        if let Some(link) = e.attr("link").map(str::trim).filter(|l| !l.is_empty()) {
            let corner = |x: f32, y: f32| {
                let (x, y) = ts.map(f64::from(x), f64::from(y))?;
                Some((x as f32, y as f32))
            };
            let corners = area.and_then(|b| {
                Some([
                    corner(b.left(), b.top())?,
                    corner(b.right(), b.top())?,
                    corner(b.right(), b.bottom())?,
                    corner(b.left(), b.bottom())?,
                ])
            });
            if let Some(corners) = corners {
                found.push(LinkArea {
                    link: link.to_string(),
                    label: e
                        .attr("alt")
                        .or_else(|| self.doc.text_of(e, &self.lang))
                        .map(str::to_string),
                    corners,
                    item: std::ptr::from_ref(e) as usize,
                });
            }
        }
        if matches!(e.kind, ElementKind::Layer | ElementKind::Group) {
            for child in &e.children {
                self.collect_links(frame, child, &ts, found);
            }
        }
    }

    /// Whether anything in an element is composited with a blend mode other
    /// than `normal`. Such an element cannot be drawn on a surface of its
    /// own first: its blending has to see what is under it.
    fn mixes(&self, e: &Element) -> bool {
        let named = |holder: &Element| holder.attr("blend").is_some_and(|b| b.trim() != "normal");
        named(e)
            || self.style(e).is_some_and(named)
            || self.hover_style(e).is_some_and(named)
            || e.animations.iter().any(|a| a.attr("attr") == Some("blend"))
            || (e.kind == ElementKind::Use && self.definition(e).is_some_and(|d| self.mixes(d)))
            || e.children.iter().any(|child| self.mixes(child))
    }

    /// Whether anything in an element has the `backdrop` filter, which reads
    /// the picture under it. What such an element draws depends on the
    /// video, so it is drawn afresh every frame and never kept.
    fn frosts(&self, e: &Element) -> bool {
        names_backdrop(e)
            || self.style(e).is_some_and(names_backdrop)
            || self.hover_style(e).is_some_and(names_backdrop)
            || (e.kind == ElementKind::Use && self.definition(e).is_some_and(|d| self.frosts(d)))
            || e.children.iter().any(|child| self.frosts(child))
    }

    /// A number that is the same for two timestamps only if their frames
    /// are the same picture (but for the chance of two different pictures
    /// hashing alike, which at 64 bits is not worth worrying about). A
    /// player compares it with the last frame's to skip drawing while
    /// nothing moves.
    pub fn frame_key(&self, pts: Rational) -> Result<u64, RenderError> {
        let timeline = Timeline::build(&self.doc).map_err(RenderError::Timing)?;
        let frame = Frame::new(&timeline, pts);
        let mut hasher = DefaultHasher::new();
        for entry in timeline.entries().iter().filter(|e| e.depth == 0) {
            self.hash_changes(&frame, entry.element, false, &mut hasher);
        }
        Ok(hasher.finish())
    }

    /// Hashes everything about an element and what is inside it that can
    /// differ from one frame to another: which elements are on screen, and
    /// the value of every animated attribute. The rest of a document is the
    /// same in every frame. With `own`, the element is known to be on
    /// screen and its opacity, blend mode and pin are left out, because
    /// they are applied after it is drawn.
    fn hash_changes(&self, frame: &Frame, e: &Element, own: bool, hasher: &mut DefaultHasher) {
        // Elements reached through <use> are not on the timeline and never
        // change, so there is nothing to follow there.
        if let Some(entry) = frame.entries.get(&std::ptr::from_ref(e)) {
            if !own {
                let visible = entry.interval.contains(frame.time);
                visible.hash(hasher);
                if !visible {
                    return;
                }
            }
            for animation in &entry.animations {
                if own && matches!(animation.attr, "opacity" | "blend" | "pin") {
                    continue;
                }
                animation.attr.hash(hasher);
                self.value(frame, e, animation.attr).hash(hasher);
            }
        }
        // Being pointed at changes an element only if it has a style for it.
        if self.hover_style(e).is_some() {
            self.is_hot(e).hash(hasher);
        }
        for child in &e.children {
            self.hash_changes(frame, child, false, hasher);
        }
    }

    /// Identifies what an element draws on its own surface this frame:
    /// where it is, and everything in it that can change.
    fn content_key(&self, frame: &Frame, e: &Element, ts: Transform) -> u64 {
        let mut hasher = DefaultHasher::new();
        for v in [ts.sx, ts.kx, ts.ky, ts.sy, ts.tx, ts.ty] {
            v.to_bits().hash(&mut hasher);
        }
        self.hash_changes(frame, e, true, &mut hasher);
        hasher.finish()
    }

    /// An empty surface of the scene's size, new or used before.
    fn scratch(&self) -> Surface {
        let kept = self.scratch.borrow_mut().pop();
        kept.unwrap_or_else(|| Surface::new(self.width, self.height))
    }

    /// Hands a surface back to be used again.
    fn recycle(&self, mut surface: Surface) {
        surface.clear();
        self.scratch.borrow_mut().push(surface);
    }

    /// An attribute's value this frame: the element's own, else its style's,
    /// then overridden by whichever animation of it started most recently.
    /// While the element is pointed at, what its `hoverStyle` sets comes
    /// before all of those.
    fn value(&self, frame: &Frame, e: &Element, name: &str) -> Option<String> {
        if name != "id" && self.is_hot(e) {
            if let Some(value) = self.hover_style(e).and_then(|s| s.attr(name)) {
                return Some(value.to_string());
            }
        }
        let mut value = e
            .attr(name)
            .or_else(|| self.style(e)?.attr(name))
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

    /// The transform an element draws with: its parent's, then its own
    /// anchor and `transform`.
    fn placed(&self, frame: &Frame, e: &Element, parent: Transform) -> Transform {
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
        ts
    }

    fn element(
        &self,
        frame: &Frame,
        e: &Element,
        parent: Transform,
        target: &mut Surface,
        // What is under the element, when that is not `target`: the surface
        // the group this element is part of will be composited onto.
        under: Option<&Surface>,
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

        let blend = self
            .value(frame, e, "blend")
            .and_then(|b| BlendMode::parse(&b))
            .unwrap_or(BlendMode::Normal);
        if let Some(points) = self.pin(frame, e) {
            return self.pinned(frame, e, parent, points, target, opacity, blend);
        }
        let ts = self.placed(frame, e, parent);
        self.composite(frame, e, ts, target, under, opacity, blend)
    }

    /// The four points an element is pinned to, in the coordinates of what
    /// it is inside, if it has a `pin`.
    fn pin(&self, frame: &Frame, e: &Element) -> Option<[(f64, f64); 4]> {
        golf_core::pin_points(&self.value(frame, e, "pin")?)
    }

    /// The box of a pinned element that goes to its four points: its
    /// `pinBox`, or the box round what it draws.
    fn pin_rect(&self, frame: &Frame, e: &Element) -> Option<[f64; 4]> {
        if let Some(rect) = self
            .value(frame, e, "pinBox")
            .and_then(|b| golf_core::pin_box(&b))
        {
            return Some(rect);
        }
        let b = self.extent(frame, e, true)?;
        Some([b.x(), b.y(), b.width(), b.height()].map(f64::from))
    }

    /// Draws an element with a corner pin: flat first, on a surface of its
    /// own, at the size the pin shows it, and then as it looks with its box
    /// pinned to the four points. Only what is inside the box is drawn.
    #[allow(clippy::too_many_arguments)]
    fn pinned(
        &self,
        frame: &Frame,
        e: &Element,
        parent: Transform,
        points: [(f64, f64); 4],
        target: &mut Surface,
        opacity: f32,
        blend: BlendMode,
    ) -> Result<(), RenderError> {
        let Some(rect) = self.pin_rect(frame, e) else {
            return Ok(());
        };
        // A pin to a shape no rectangle can look like has no picture.
        let Some(pin) = Projection::pin(rect, points) else {
            return Ok(());
        };
        let shown = pin.then(&Projection::from_affine(parent));
        let [x, y, w, h] = rect;
        let corners = [(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
        let mut quad = [(0.0, 0.0); 4];
        for (place, (cx, cy)) in quad.iter_mut().zip(corners) {
            let Some(point) = shown.map(cx, cy) else {
                return Ok(());
            };
            *place = point;
        }

        // The flat picture is drawn large enough that its longest pinned
        // edges are shown at one pixel for one, but never larger than a
        // surface holds.
        let zoom = self.zoom.get();
        let (sx, sy) = self.canvas.get_scale();
        let (sx, sy) = (f64::from(sx * zoom), f64::from(sy * zoom));
        let side = |a: usize, b: usize| (quad[a].0 - quad[b].0).hypot(quad[a].1 - quad[b].1);
        let across = side(0, 1).max(side(3, 2));
        let down = side(0, 3).max(side(1, 2));
        let (flat_w, flat_h) = (w * sx, h * sy);
        let mut k = (across / flat_w).max(down / flat_h);
        // While a pin moves, the size it needs changes a little every
        // frame. Taking the next of a few fixed sizes instead lets the flat
        // picture be kept from one frame to the next.
        let moving = frame
            .entries
            .get(&std::ptr::from_ref(e))
            .is_some_and(|entry| entry.animations.iter().any(|a| a.attr == "pin"));
        if moving && k.is_finite() && k > 0.0 {
            k = 2f64.powf((k.log2() * 4.0).ceil() / 4.0);
        }
        let k = k
            .min(f64::from(self.width) / flat_w)
            .min(f64::from(self.height) / flat_h);
        if !(k.is_finite() && k > 0.0) {
            return Ok(());
        }
        let flat_ts = Transform::from_scale((sx * k) as f32, (sy * k) as f32)
            .pre_translate(-x as f32, -y as f32);
        let Some(to_flat) = flat_ts
            .invert()
            .map(|back| Projection::from_affine(back).then(&shown))
            .and_then(|out| out.inverse())
        else {
            return Ok(());
        };

        let mut flat = self.scratch();
        self.zoom.set(zoom * k as f32);
        let drawn = self.composite(frame, e, flat_ts, &mut flat, None, 1.0, BlendMode::Normal);
        self.zoom.set(zoom);
        drawn?;
        let mut pinned = self.scratch();
        pinned.draw_projected(&flat, (flat_w * k, flat_h * k), &to_flat, quad);
        target.blend(&pinned, opacity, blend);
        self.recycle(flat);
        self.recycle(pinned);
        Ok(())
    }

    /// Draws an element where `ts` puts it, with its filters, then
    /// composites it with an opacity and a blend mode.
    #[allow(clippy::too_many_arguments)]
    fn composite(
        &self,
        frame: &Frame,
        e: &Element,
        ts: Transform,
        target: &mut Surface,
        under: Option<&Surface>,
        opacity: f32,
        blend: BlendMode,
    ) -> Result<(), RenderError> {
        // A filter list that does not parse, or names a colour that is not
        // one, is no filter at all; the validator reports it.
        let filters: Vec<(Filter, [f32; 4])> = self
            .value(frame, e, "filter")
            .and_then(|f| Filter::parse_list(&f).ok())
            .and_then(|list| {
                list.into_iter()
                    .map(|filter| {
                        let tint = match &filter {
                            Filter::Shadow { colour, .. }
                            | Filter::Outline { colour, .. }
                            | Filter::Backdrop { colour, .. } => {
                                self.space.graphics8(svg::colour(colour)?)
                            }
                            Filter::Blur { .. } => [0.0; 4],
                        };
                        Some((filter, tint))
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Most elements are drawn straight onto the frame.
        // Elements reached through <use> are left to the <use> that draws
        // them, and an element that blends with what is under it cannot be
        // drawn anywhere else first.
        let plain = opacity >= 1.0 && filters.is_empty() && blend == BlendMode::Normal;
        let timed = frame.entries.contains_key(&std::ptr::from_ref(e));
        let frosts = self.frosts(e);
        if plain && (!timed || frosts || self.mixes(e)) {
            return self.content(frame, e, ts, target, under);
        }

        // The rest are drawn on a surface of their own first, and that
        // drawing is kept for as long as nothing in it changes:
        //
        // - an element with an opacity, a filter or a blend mode, which
        //   apply to it as a whole. A title fading in is set and filtered
        //   twice, not once a frame;
        // - any other layer or item that came out the same two frames
        //   running, so that the parts of a picture that stand still cost
        //   almost nothing while another part moves.
        let id = std::ptr::from_ref(e);
        let key = self.content_key(frame, e, ts);
        // Whether the element came out the same last frame: only then is
        // its drawing worth the copy that keeping it takes.
        let mut settled = false;
        if !frosts {
            let mut cache = self.cache.borrow_mut();
            let now = cache.frame;
            if let Some(kept) = cache.composites.get_mut(&id).filter(|c| c.key == key) {
                kept.used = now;
                if let Some(bounds) = kept.bounds {
                    target.blend_copy(bounds, &kept.px, opacity, blend);
                }
                return Ok(());
            }
            settled = cache.settled.insert(id, key) == Some(key);
            if plain && !settled {
                drop(cache);
                return self.content(frame, e, ts, target, under);
            }
        }

        // Drawn apart, the element and what is inside it are over whatever
        // the element as a whole will be composited onto.
        let mut own = self.scratch();
        self.content(frame, e, ts, &mut own, Some(under.unwrap_or(target)))?;
        let (sx, sy) = self.canvas.get_scale();
        let (sx, sy) = (sx * self.zoom.get(), sy * self.zoom.get());
        // Each filter works on the picture the one before it left.
        let mut drawn = own;
        for (filter, tint) in filters {
            let (sx, sy) = (f64::from(sx), f64::from(sy));
            match filter {
                Filter::Blur { radius } => {
                    drawn.gaussian_blur((radius / 2.0 * sx) as f32, (radius / 2.0 * sy) as f32);
                }
                Filter::Shadow { dx, dy, blur, .. } => {
                    let offset = ((dx * sx).round() as i64, (dy * sy).round() as i64);
                    drawn.shadow_under(
                        offset,
                        tint,
                        (blur / 2.0 * sx) as f32,
                        (blur / 2.0 * sy) as f32,
                    );
                }
                Filter::Backdrop { radius, .. } => {
                    let mut glass = self.scratch();
                    glass.draw_backdrop(
                        under.unwrap_or(target),
                        &drawn,
                        (radius / 2.0 * sx) as f32,
                        (radius / 2.0 * sy) as f32,
                        tint,
                    );
                    self.recycle(std::mem::replace(&mut drawn, glass));
                }
                Filter::Outline { width, .. } => {
                    drawn.outline_under((width * sx) as f32, (width * sy) as f32, tint);
                }
            }
        }
        if settled {
            self.keep(id, key, &drawn);
        }
        if opacity >= 1.0 && blend == BlendMode::Normal {
            target.take(&mut drawn);
        } else {
            target.blend(&drawn, opacity, blend);
        }
        self.recycle(drawn);
        Ok(())
    }

    /// Keeps a copy of an element's drawing for later frames, within a
    /// budget of two frames' worth of pixels: the drawings unused for
    /// longest make way, but never one used this frame.
    fn keep(&self, id: *const Element, key: u64, drawn: &Surface) {
        let mut cache = self.cache.borrow_mut();
        let now = cache.frame;
        let mut px = cache.composites.remove(&id).map_or_else(Vec::new, |c| c.px);
        let bounds = drawn.copy_dirty(&mut px);
        let budget = 2 * self.width as usize * self.height as usize;
        let mut held: usize = cache.composites.values().map(|c| c.px.len()).sum();
        while held + px.len() > budget {
            let oldest = cache
                .composites
                .iter()
                .filter(|(_, c)| c.used < now)
                .min_by_key(|(_, c)| c.used)
                .map(|(id, c)| (*id, c.px.len()));
            let Some((oldest, size)) = oldest else { return };
            cache.composites.remove(&oldest);
            held -= size;
        }
        let used = now;
        cache.composites.insert(
            id,
            Composite {
                key,
                bounds,
                px,
                used,
            },
        );
    }

    fn content(
        &self,
        frame: &Frame,
        e: &Element,
        ts: Transform,
        target: &mut Surface,
        under: Option<&Surface>,
    ) -> Result<(), RenderError> {
        let n = |name: &str| self.number(frame, e, name);
        match e.kind {
            ElementKind::Layer | ElementKind::Group => {
                for child in &e.children {
                    self.element(frame, child, ts, target, under)?;
                }
            }
            ElementKind::Text => self.text(frame, e, ts, target)?,
            ElementKind::Svg => {
                let size = n("width").zip(n("height"));
                let ctx = svg::Context {
                    space: self.space,
                    root: e,
                    defs: &self.doc.defs,
                    pool: &self.scratch,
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
                    self.element(frame, def, ts, target, under)?;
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
    fn text_layout(
        &self,
        frame: &Frame,
        e: &Element,
    ) -> Result<Option<Rc<text::Layout>>, RenderError> {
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
        // Shaping and outlining text is slow, and the same text is set the
        // same way frame after frame.
        let key = OutlineKey {
            font: font_id.clone(),
            text: block.text.to_string(),
            size: block.size.to_bits(),
            width: block.width.map(f32::to_bits),
            align: block.align as u8,
            shrink: block.shrink,
        };
        if let Some(set) = self.cache.borrow().outlines.get(&key) {
            return Ok(Some(set.clone()));
        }
        let set = Rc::new(
            text::layout(font, &block).map_err(|message| RenderError::Font {
                src: font_id.clone(),
                message,
            })?,
        );
        let mut cache = self.cache.borrow_mut();
        if cache.outlines.len() >= MAX_OUTLINES {
            cache.outlines.clear();
        }
        cache.outlines.insert(key, set.clone());
        Ok(Some(set))
    }

    /// The box around what an element draws, in its own coordinates,
    /// before its `transform`: what `origin="centre"` pivots on.
    fn bounds(&self, frame: &Frame, e: &Element) -> Option<Rect> {
        self.extent(frame, e, false)
    }

    /// The box round an element, with or without the plates behind its
    /// text. A plate is part of where a link is followed from, but not of
    /// the box a `centre` origin is the middle of.
    fn extent(&self, frame: &Frame, e: &Element, plates: bool) -> Option<Rect> {
        let n = |name: &str| self.number(frame, e, name).unwrap_or(0.0);
        match e.kind {
            ElementKind::Text => {
                let set = self.text_layout(frame, e).ok()??;
                let glyphs = set.path.as_ref()?.bounds();
                let plate = if plates {
                    self.plate(frame, e, &set).map(|(path, _)| path.bounds())
                } else {
                    None
                };
                plate
                    .map_or(glyphs, |plate| union(glyphs, plate))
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
                self.extent(frame, def, plates)?
                    .transform(Transform::from_translate(n("x"), n("y")))
            }
            ElementKind::Layer | ElementKind::Group => e
                .children
                .iter()
                .filter_map(|child| {
                    // A child's box as its parent sees it: where its pin
                    // puts it, or moved by its own anchor and transform.
                    if let Some(points) = self.pin(frame, child) {
                        if !golf_core::pin_is_convex(&points) {
                            return None;
                        }
                        let of = |pick: fn(f64, f64) -> f64, axis: fn(&(f64, f64)) -> f64| {
                            points.iter().map(axis).reduce(pick).unwrap_or(0.0) as f32
                        };
                        return Rect::from_ltrb(
                            of(f64::min, |p| p.0),
                            of(f64::min, |p| p.1),
                            of(f64::max, |p| p.0),
                            of(f64::max, |p| p.1),
                        );
                    }
                    let b = self.extent(frame, child, plates)?;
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
                .reduce(union),
            _ => None,
        }
    }

    /// The plate behind a text item and its colour, if it has a `box`: one
    /// rectangle around the block, or one for each line. It is in the
    /// text's own coordinates, before its `x` and `y`.
    fn plate(
        &self,
        frame: &Frame,
        e: &Element,
        set: &text::Layout,
    ) -> Option<(tiny_skia::Path, [u8; 4])> {
        set.path.as_ref()?;
        let colour = self.value(frame, e, "box").and_then(|c| svg::colour(&c))?;
        let (pad_y, pad_x) = self
            .value(frame, e, "boxPadding")
            .and_then(|p| padding(&p))
            .unwrap_or((0.0, 0.0));
        let radius = self.number(frame, e, "boxRadius").unwrap_or(0.0);
        let block = text::block_box(&set.lines);
        let lines = match self.value(frame, e, "boxFit").as_deref() {
            Some("lines") => set.lines.as_slice(),
            _ => block.as_slice(),
        };
        Some((text::plate(lines, pad_x, pad_y, radius)?, colour))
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
        let Some(set) = self.text_layout(frame, e)? else {
            return Ok(());
        };
        let x = self.number(frame, e, "x").unwrap_or(0.0);
        let y = self.number(frame, e, "y").unwrap_or(0.0);
        let ts = ts.pre_translate(x, y);

        // The plate goes under the glyphs: one rectangle around the block,
        // or one for each line.
        if let Some((path, colour)) = self.plate(frame, e, &set) {
            let paint = Paint::Solid(self.space.graphics8(colour));
            target.fill_path(&path, ts, &paint, FillRule::Winding);
        }
        let Some(path) = &set.path else {
            return Ok(());
        };
        let fill = self
            .value(frame, e, "fill")
            .and_then(|c| svg::colour(&c))
            .unwrap_or([0, 0, 0, 255]);
        let paint = Paint::Solid(self.space.graphics8(fill));
        target.fill_path(path, ts, &paint, FillRule::Winding);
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

/// The smallest box that holds two others.
fn union(a: Rect, b: Rect) -> Rect {
    Rect::from_ltrb(
        a.left().min(b.left()),
        a.top().min(b.top()),
        a.right().max(b.right()),
        a.bottom().max(b.bottom()),
    )
    .unwrap_or(a)
}

/// Reads `boxPadding`: one number for every side, or two, down then across.
/// Returns `(down, across)`.
fn padding(text: &str) -> Option<(f32, f32)> {
    let mut parts = text.split([' ', ',']).filter(|p| !p.is_empty());
    let down: f32 = parts.next()?.parse().ok()?;
    let across: f32 = match parts.next() {
        Some(part) => part.parse().ok()?,
        None => down,
    };
    (parts.next().is_none() && down >= 0.0 && across >= 0.0).then_some((down, across))
}

/// Whether an element's own `filter`, as written or as animated, has the
/// `backdrop` filter in it.
fn names_backdrop(e: &Element) -> bool {
    let has = |value: Option<&str>| value.is_some_and(|v| v.contains("backdrop("));
    has(e.attr("filter"))
        || e.animations
            .iter()
            .filter(|a| a.attr("attr") == Some("filter"))
            .any(|a| {
                has(a.attr("from"))
                    || has(a.attr("to"))
                    || a.keys.iter().any(|k| has(k.attr("value")))
            })
}

/// The animated value of an attribute, or `None` while the animation has not
/// started. `base` is the value the attribute has without this animation.
fn sample(animation: &ResolvedAnimation, time: Rational, base: Option<&str>) -> Option<String> {
    match animation.phase(time) {
        Phase::Before => None,
        Phase::After => animation
            .points
            .last()?
            .value
            .as_deref()
            .map(str::to_string),
        Phase::Active { segment, eased, .. } => {
            let from = animation.points[segment].value.as_deref().or(base)?;
            let to = animation.points[segment + 1].value.as_deref()?;
            Some(interpolate(from, to, eased))
        }
    }
}

/// Interpolates two attribute values: numbers, lists of as many numbers as
/// each other, and transform lists made of the same functions, are blended;
/// anything else holds `from` until the end.
fn interpolate(from: &str, to: &str, t: f64) -> String {
    let lerp = |a: f64, b: f64| a + (b - a) * t;
    if let (Ok(a), Ok(b)) = (from.trim().parse::<f64>(), to.trim().parse::<f64>()) {
        return lerp(a, b).to_string();
    }
    // Lists of as many numbers as each other, such as the points of a pin.
    let list = |text: &str| {
        text.split(|c: char| c.is_whitespace() || c == ',')
            .filter(|p| !p.is_empty())
            .map(|p| p.parse::<f64>().ok())
            .collect::<Option<Vec<f64>>>()
    };
    if let (Some(a), Some(b)) = (list(from), list(to)) {
        if a.len() == b.len() && a.len() > 1 {
            let mixed: Vec<String> = a
                .iter()
                .zip(&b)
                .map(|(p, q)| lerp(*p, *q).to_string())
                .collect();
            return mixed.join(" ");
        }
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
}
